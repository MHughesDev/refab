//! The application-service calls the tools make, one method per call, so a
//! test can stand in for the services and see which one a tool called with
//! what (`service-call tests`). [`AppBackend`] is the real one: each method
//! is the service's public function, called as the agent's [`Principal`],
//! so the service applies its own policy too. Reads that take a database
//! transaction open and close it here; that is plumbing, not a rule.

use async_trait::async_trait;
use refab_config::{AgentGrant, Layer, LayerStack, Scope, Write};
use refab_policy::{Actor, InstallFacts, Reason, SettingsRequest};
use refab_protocol::{AgentId, JobId, PrinterId};
use serde_json::{Map, Value};

use crate::activity::{self, Record};
use crate::config::{self, SettingsDoc, Target};
use crate::error::ServiceError;
use crate::files::{self, NewFile, UploadUrl};
use crate::fleet::discovery::{self, AddFound, ScanResult};
use crate::fleet::profile::PrinterProfile;
use crate::fleet::{self, Added, HomeRequest, PrinterRecord, SentCommand, SetTemperatureRequest};
use crate::grants;
use crate::jobs::{self, JobView, ListJobs, QueueJob};
use crate::principal::Principal;
use crate::projects::manifest::Note;
use crate::projects::{self, ListProjects, NewProject, PersonAction, Project, Summary};
use crate::state::AppState;
use crate::tools::guides::{self, GuideSearch, GuideSummary, GuideText};

/// What an agent asked to change, and where.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum SettingsAsk {
    /// The install's settings.
    Install,
    /// A printer's settings.
    Printer(PrinterId),
    /// An agent grant's fields.
    Grant(AgentId),
}

/// The policy's answer to an agent's settings request. Nothing is ever
/// stored from it: `request_settings_change` changes nothing.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SettingsVerdict {
    /// The first key the answer is about.
    pub key: String,
    /// `Err` with the policy's reason (normally `settings_change_refused`
    /// with a link), or `Ok` if the policy would have let the agent write
    /// it (an `agent_bounded` field, within bounds).
    pub outcome: Result<(), Reason>,
}

/// One method per application-service call a tool makes.
#[async_trait]
pub(crate) trait Backend: Send + Sync {
    /// `fleet::list_printers`, only the printers `who` reaches.
    async fn list_printers(&self, who: &Principal) -> Result<Vec<PrinterRecord>, ServiceError>;
    /// `fleet::get_printer`.
    async fn get_printer(
        &self,
        who: &Principal,
        printer: &PrinterId,
    ) -> Result<PrinterRecord, ServiceError>;
    /// `fleet::profile::printer_profile`.
    async fn printer_profile(
        &self,
        who: &Principal,
        printer: &PrinterId,
    ) -> Result<PrinterProfile, ServiceError>;
    /// `fleet::discovery::scan`.
    async fn scan_for_printers(&self, who: &Principal) -> Result<ScanResult, ServiceError>;
    /// `fleet::discovery::add_found`.
    async fn add_found_printer(
        &self,
        who: &Principal,
        req: AddFound,
    ) -> Result<Added, ServiceError>;
    /// `files::create_upload`.
    async fn create_upload(&self, who: &Principal, req: NewFile)
    -> Result<UploadUrl, ServiceError>;
    /// `jobs::queue`.
    async fn queue_job(&self, who: &Principal, req: QueueJob) -> Result<JobView, ServiceError>;
    /// `jobs::request_print`.
    async fn request_print(&self, who: &Principal, job: &JobId) -> Result<JobView, ServiceError>;
    /// `jobs::get`.
    async fn get_job(&self, who: &Principal, job: &JobId) -> Result<JobView, ServiceError>;
    /// `jobs::list`.
    async fn list_jobs(
        &self,
        who: &Principal,
        filter: ListJobs,
    ) -> Result<Vec<JobView>, ServiceError>;
    /// `jobs::cancel`.
    async fn cancel_job(&self, who: &Principal, job: &JobId) -> Result<JobView, ServiceError>;
    /// `jobs::pause`.
    async fn pause_job(&self, who: &Principal, job: &JobId) -> Result<JobView, ServiceError>;
    /// `jobs::resume`.
    async fn resume_job(&self, who: &Principal, job: &JobId) -> Result<JobView, ServiceError>;
    /// `fleet::set_temperature`.
    async fn set_temperature(
        &self,
        who: &Principal,
        printer: &PrinterId,
        req: SetTemperatureRequest,
    ) -> Result<SentCommand, ServiceError>;
    /// `fleet::home`.
    async fn home(
        &self,
        who: &Principal,
        printer: &PrinterId,
        req: HomeRequest,
    ) -> Result<SentCommand, ServiceError>;
    /// `config::get`.
    async fn get_settings(
        &self,
        who: &Principal,
        target: Target,
    ) -> Result<SettingsDoc, ServiceError>;
    /// `refab_policy::decide_settings_change` or `decide_grant_change` for
    /// the agent, against the stored settings; never stores anything.
    async fn decide_settings_request(
        &self,
        agent: &AgentGrant,
        ask: SettingsAsk,
        changes: Map<String, Value>,
    ) -> Result<SettingsVerdict, ServiceError>;
    /// `activity::recent`.
    async fn activity(&self, who: &Principal, limit: u32) -> Result<Vec<Record>, ServiceError>;
    /// `projects::list`.
    async fn list_projects(
        &self,
        who: &Principal,
        q: ListProjects,
    ) -> Result<Vec<Summary>, ServiceError>;
    /// `projects::get`.
    async fn get_project(&self, who: &Principal, project_id: &str)
    -> Result<Project, ServiceError>;
    /// `projects::create`.
    async fn create_project(
        &self,
        who: &Principal,
        req: NewProject,
    ) -> Result<Project, ServiceError>;
    /// `projects::add_note`.
    async fn add_project_note(
        &self,
        who: &Principal,
        project_id: &str,
        text: String,
    ) -> Result<Note, ServiceError>;
    /// `projects::request_change`: always `human_only`, with where the
    /// person does it.
    async fn request_project_change(
        &self,
        who: &Principal,
        action: PersonAction,
        project_id: Option<&str>,
    ) -> (ServiceError, Value);
    /// `guides::search`.
    async fn search_setup_guides(
        &self,
        who: &Principal,
        req: GuideSearch,
    ) -> Result<Vec<GuideSummary>, ServiceError>;
    /// `guides::read`.
    async fn read_setup_guide(
        &self,
        who: &Principal,
        guide_id: &str,
        section: Option<&str>,
    ) -> Result<GuideText, ServiceError>;
}

/// The real services.
pub(crate) struct AppBackend<'a>(pub &'a AppState);

#[async_trait]
impl Backend for AppBackend<'_> {
    async fn list_printers(&self, who: &Principal) -> Result<Vec<PrinterRecord>, ServiceError> {
        let mut tx = self.0.db.read().await?;
        let mut printers = fleet::list_printers(&mut tx).await?;
        tx.rollback().await?;
        // As the HTTP route does: an agent sees only its allow-list.
        printers.retain(|p| PrinterId::parse(&p.printer_id).is_ok_and(|id| who.reaches(&id)));
        Ok(printers)
    }

    async fn get_printer(
        &self,
        _who: &Principal,
        printer: &PrinterId,
    ) -> Result<PrinterRecord, ServiceError> {
        let mut tx = self.0.db.read().await?;
        let record = fleet::get_printer(&mut tx, printer).await?;
        tx.rollback().await?;
        Ok(record)
    }

    async fn printer_profile(
        &self,
        who: &Principal,
        printer: &PrinterId,
    ) -> Result<PrinterProfile, ServiceError> {
        fleet::profile::printer_profile(self.0, who, printer).await
    }

    async fn scan_for_printers(&self, who: &Principal) -> Result<ScanResult, ServiceError> {
        discovery::scan(self.0, who).await
    }

    async fn add_found_printer(
        &self,
        who: &Principal,
        req: AddFound,
    ) -> Result<Added, ServiceError> {
        discovery::add_found(self.0, who, req).await
    }

    async fn create_upload(
        &self,
        who: &Principal,
        req: NewFile,
    ) -> Result<UploadUrl, ServiceError> {
        files::create_upload(self.0, who, &req).await
    }

    async fn queue_job(&self, who: &Principal, req: QueueJob) -> Result<JobView, ServiceError> {
        jobs::queue(self.0, who, req).await
    }

    async fn request_print(&self, who: &Principal, job: &JobId) -> Result<JobView, ServiceError> {
        jobs::request_print(self.0, who, job).await
    }

    async fn get_job(&self, who: &Principal, job: &JobId) -> Result<JobView, ServiceError> {
        jobs::get(self.0, who, job).await
    }

    async fn list_jobs(
        &self,
        who: &Principal,
        filter: ListJobs,
    ) -> Result<Vec<JobView>, ServiceError> {
        jobs::list(self.0, who, filter).await
    }

    async fn cancel_job(&self, who: &Principal, job: &JobId) -> Result<JobView, ServiceError> {
        jobs::cancel(self.0, who, job).await
    }

    async fn pause_job(&self, who: &Principal, job: &JobId) -> Result<JobView, ServiceError> {
        jobs::pause(self.0, who, job).await
    }

    async fn resume_job(&self, who: &Principal, job: &JobId) -> Result<JobView, ServiceError> {
        jobs::resume(self.0, who, job).await
    }

    async fn set_temperature(
        &self,
        who: &Principal,
        printer: &PrinterId,
        req: SetTemperatureRequest,
    ) -> Result<SentCommand, ServiceError> {
        fleet::set_temperature(self.0, who, printer, req).await
    }

    async fn home(
        &self,
        who: &Principal,
        printer: &PrinterId,
        req: HomeRequest,
    ) -> Result<SentCommand, ServiceError> {
        fleet::home(self.0, who, printer, req).await
    }

    async fn get_settings(
        &self,
        _who: &Principal,
        target: Target,
    ) -> Result<SettingsDoc, ServiceError> {
        let mut tx = self.0.db.read().await?;
        let doc = config::get(&mut tx, &target).await?;
        tx.rollback().await?;
        Ok(doc)
    }

    async fn decide_settings_request(
        &self,
        agent: &AgentGrant,
        ask: SettingsAsk,
        changes: Map<String, Value>,
    ) -> Result<SettingsVerdict, ServiceError> {
        let actor = Actor::Agent(agent.clone());
        let first = changes.keys().next().cloned().unwrap_or_default();
        let mut tx = self.0.db.read().await?;
        let verdict = match ask {
            SettingsAsk::Grant(target) => {
                let grant = grants::get(&mut tx, &target)
                    .await?
                    .ok_or(ServiceError::NotFound("agent grant"))?;
                // Each field in turn; the first refusal is the answer.
                let mut verdict = SettingsVerdict {
                    key: first,
                    outcome: Ok(()),
                };
                for (key, value) in changes {
                    let d = refab_policy::decide_grant_change(
                        &actor,
                        &grant.grant,
                        &key,
                        value.clone(),
                    );
                    if let Err(reason) = d.outcome {
                        verdict = SettingsVerdict {
                            key,
                            outcome: Err(reason),
                        };
                        break;
                    }
                }
                verdict
            }
            SettingsAsk::Install | SettingsAsk::Printer(_) => {
                let (scope, stack) = stored_stack(&mut tx, &ask).await?;
                let writes: Vec<Write> = changes
                    .into_iter()
                    .map(|(key, value)| Write {
                        key,
                        value: Some(value),
                    })
                    .collect();
                let install = InstallFacts {
                    kill_switch: false,
                    utc_offset_s: None,
                };
                let d = refab_policy::decide_settings_change(&SettingsRequest {
                    actor: &actor,
                    install: &install,
                    stack: &stack,
                    target: scope,
                    writes: &writes,
                    now: self.0.clock.now(),
                });
                let key = match &d.outcome {
                    Err(Reason::SettingsChangeRefused { key, .. }) => key.clone(),
                    _ => first,
                };
                SettingsVerdict {
                    key,
                    outcome: d.outcome.map(|_| ()),
                }
            }
        };
        tx.rollback().await?;
        Ok(verdict)
    }

    async fn activity(&self, _who: &Principal, limit: u32) -> Result<Vec<Record>, ServiceError> {
        let mut tx = self.0.db.read().await?;
        let entries = activity::recent(&mut tx, i64::from(limit)).await?;
        tx.rollback().await?;
        Ok(entries)
    }

    async fn list_projects(
        &self,
        who: &Principal,
        q: ListProjects,
    ) -> Result<Vec<Summary>, ServiceError> {
        projects::list(self.0, who, q).await
    }

    async fn get_project(
        &self,
        who: &Principal,
        project_id: &str,
    ) -> Result<Project, ServiceError> {
        projects::get(self.0, who, project_id).await
    }

    async fn create_project(
        &self,
        who: &Principal,
        req: NewProject,
    ) -> Result<Project, ServiceError> {
        projects::create(self.0, who, req).await
    }

    async fn add_project_note(
        &self,
        who: &Principal,
        project_id: &str,
        text: String,
    ) -> Result<Note, ServiceError> {
        projects::add_note(self.0, who, project_id, text).await
    }

    async fn request_project_change(
        &self,
        _who: &Principal,
        action: PersonAction,
        project_id: Option<&str>,
    ) -> (ServiceError, Value) {
        projects::request_change(action, project_id)
    }

    async fn search_setup_guides(
        &self,
        who: &Principal,
        req: GuideSearch,
    ) -> Result<Vec<GuideSummary>, ServiceError> {
        guides::search(self.0, who, req).await
    }

    async fn read_setup_guide(
        &self,
        _who: &Principal,
        guide_id: &str,
        section: Option<&str>,
    ) -> Result<GuideText, ServiceError> {
        guides::read(guide_id, section)
    }
}

/// The layers that apply to the install or a printer, as stored now
/// (install; install, bridge and printer), read through `config::get`.
async fn stored_stack(
    tx: &mut crate::db::Tx,
    ask: &SettingsAsk,
) -> Result<(Scope, LayerStack), ServiceError> {
    let layer = |scope: Scope, printer: Option<PrinterId>, doc: SettingsDoc| {
        Layer::from_map(scope, printer, doc.layer)
            .map_err(|r| ServiceError::Internal(format!("stored layer is invalid: {r}")))
    };
    let mut layers = vec![layer(
        Scope::Install,
        None,
        config::get(tx, &Target::Install).await?,
    )?];
    let scope = match ask {
        SettingsAsk::Printer(p) => {
            let device = config::printer_device(tx, p).await?;
            layers.push(layer(
                Scope::Bridge,
                None,
                config::get(tx, &Target::Bridge(device)).await?,
            )?);
            layers.push(layer(
                Scope::Printer,
                Some(p.clone()),
                config::get(tx, &Target::Printer(p.clone())).await?,
            )?);
            Scope::Printer
        }
        _ => Scope::Install,
    };
    let stack = LayerStack::new(layers).map_err(ServiceError::internal)?;
    Ok((scope, stack))
}
