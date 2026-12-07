//! The application-service calls the tools make, one method per call, so a
//! test can stand in for the services and see which one a tool called with
//! what (`service-call tests`). [`AppBackend`] is the real one: each method
//! is the service's public function, called as the agent's [`Principal`],
//! so the service applies its own policy too. Reads that take a database
//! transaction open and close it here; that is plumbing, not a rule.

use async_trait::async_trait;
use refab_config::AgentGrant;
use refab_policy::{Actor, Reason};
use refab_protocol::{AgentId, JobId, PrinterId};
use serde_json::{Map, Value};

use crate::activity::{self, Record};
use crate::config::{self, SettingsDoc, Target};
use crate::designs;
use crate::error::ServiceError;
use crate::files::{self, NewFile, UploadUrl};
use crate::fleet::discovery::{self, AddFound, ScanResult};
use crate::fleet::logbook::{self, LogEntry, LogEvent, LogFilter, LogPage};
use crate::fleet::profile::PrinterProfile;
use crate::fleet::query::{QueryAnswerView, QueryRequest};
use crate::fleet::setup::{self, Proposed, SetupChange, SetupResult};
use crate::fleet::{
    self, Added, HomeRequest, MoveRequest, PrinterRecord, PrinterStatus, SentCommand,
    SetTemperatureRequest,
};
use crate::grants;
use crate::jobs::routing::Route;
use crate::jobs::{self, Best, JobView, ListJobs, QueueRequest};
use crate::principal::Principal;
use crate::projects::manifest::Note;
use crate::projects::{self, ListProjects, NewProject, PersonAction, Project, Summary};
use crate::slicing::{self, SliceRequest, SliceView};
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

/// The answer to an agent's settings request. No setting is ever changed
/// by it: `request_settings_change` at most stores a proposal the person
/// can save (ADR-0037).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SettingsVerdict {
    /// The first key the answer is about.
    pub key: String,
    /// `Err` with the reason (normally `settings_change_refused` with a
    /// link, or `invalid_setting` with the person's check's code), or `Ok`
    /// if the policy would have let the agent write it (never returned once
    /// proposals are stored: kept for the grant path).
    pub outcome: Result<(), Reason>,
    /// The proposal stored for the person, if any.
    pub proposal_id: Option<String>,
    /// The key named a secret: nothing was stored, the value was dropped.
    pub secret: bool,
    /// The code of the person's check a value failed, for a key the agent
    /// may not write (`detail.invalid`).
    pub invalid: Option<&'static str>,
}

/// What `get_settings` reads: the layer and, for a printer, its marks.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SettingsRead {
    /// The settings document.
    pub doc: SettingsDoc,
    /// Who set each key, for a printer.
    pub marks: Option<Map<String, Value>>,
}

/// One method per application-service call a tool makes.
#[async_trait]
pub(crate) trait Backend: Send + Sync {
    /// `fleet::list_printers_for`: only the printers `who` reaches.
    async fn list_printers(&self, who: &Principal) -> Result<Vec<PrinterRecord>, ServiceError>;
    /// `fleet::printer_status`: the printer, its current job and camera.
    async fn printer_status(
        &self,
        who: &Principal,
        printer: &PrinterId,
    ) -> Result<PrinterStatus, ServiceError>;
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
    /// `jobs::queue_request`.
    async fn queue_job(&self, who: &Principal, req: QueueRequest) -> Result<JobView, ServiceError>;
    /// `slicing::slice`.
    async fn slice(&self, who: &Principal, req: SliceRequest) -> Result<JobView, ServiceError>;
    /// `slicing::get_slice`.
    async fn get_slice(&self, who: &Principal, job: &JobId) -> Result<SliceView, ServiceError>;
    /// `jobs::request_print_with`.
    async fn request_print(
        &self,
        who: &Principal,
        job: &JobId,
        best: Option<Best>,
    ) -> Result<JobView, ServiceError>;
    /// `jobs::route::for_job`: the router's dry run for a job.
    async fn route_job(&self, who: &Principal, job: &JobId) -> Result<Route, ServiceError>;
    /// `jobs::route::for_file`: the router's dry run for a model file.
    async fn route_file(&self, who: &Principal, file_id: &str) -> Result<Route, ServiceError>;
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
    /// `fleet::move_axes`.
    async fn move_axes(
        &self,
        who: &Principal,
        printer: &PrinterId,
        req: MoveRequest,
    ) -> Result<SentCommand, ServiceError>;
    /// `fleet::query::query_printer`.
    async fn query_printer(
        &self,
        who: &Principal,
        printer: &PrinterId,
        req: QueryRequest,
    ) -> Result<QueryAnswerView, ServiceError>;
    /// `config::get`, with `fleet::setup::marks` for a printer.
    async fn get_settings(
        &self,
        who: &Principal,
        target: Target,
    ) -> Result<SettingsRead, ServiceError>;
    /// `fleet::setup::propose` for the install or a printer (stores at most
    /// a proposal, never a setting), or `refab_policy::decide_grant_change`
    /// for a grant (stores nothing).
    async fn decide_settings_request(
        &self,
        who: &Principal,
        agent: &AgentGrant,
        ask: SettingsAsk,
        changes: Map<String, Value>,
        reason: Option<String>,
    ) -> Result<SettingsVerdict, ServiceError>;
    /// `fleet::setup::update`.
    async fn update_printer_setup(
        &self,
        who: &Principal,
        req: SetupChange,
    ) -> Result<Vec<SetupResult>, ServiceError>;
    /// `fleet::logbook::log_event`.
    async fn log_printer_event(
        &self,
        who: &Principal,
        ev: LogEvent,
    ) -> Result<LogEntry, ServiceError>;
    /// `fleet::logbook::get_log`.
    async fn get_printer_log(
        &self,
        who: &Principal,
        printer: &PrinterId,
        filter: LogFilter,
    ) -> Result<LogPage, ServiceError>;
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
    /// `designs::create`.
    async fn create_design(
        &self,
        who: &Principal,
        req: designs::NewDesign,
    ) -> Result<designs::Shown, ServiceError>;
    /// `designs::list`.
    async fn list_designs(
        &self,
        who: &Principal,
        q: designs::ListDesigns,
    ) -> Result<Vec<Value>, ServiceError>;
    /// `designs::get`.
    async fn get_design(
        &self,
        who: &Principal,
        design_id: &str,
        version: Option<u32>,
    ) -> Result<designs::Shown, ServiceError>;
    /// `designs::schema`.
    async fn design_schema(&self, who: &Principal) -> Result<Value, ServiceError>;
    /// `designs::answer_intake`.
    async fn answer_intake(
        &self,
        who: &Principal,
        design_id: &str,
        answers: Map<String, Value>,
    ) -> Result<designs::Shown, ServiceError>;
    /// `designs::update`.
    async fn update_design(
        &self,
        who: &Principal,
        req: designs::Revision,
    ) -> Result<designs::Shown, designs::Error>;
    /// `designs::measure`.
    async fn measure_model(
        &self,
        who: &Principal,
        req: designs::Measure,
    ) -> Result<Value, ServiceError>;
    /// `designs::preview`.
    async fn render_preview(
        &self,
        who: &Principal,
        design_id: &str,
        version: Option<u32>,
    ) -> Result<Value, ServiceError>;
    /// `designs::abandon`.
    async fn abandon_design(
        &self,
        who: &Principal,
        design_id: &str,
    ) -> Result<designs::Shown, ServiceError>;
    /// `designs::compute`.
    async fn compute_status(&self, who: &Principal) -> Result<Value, ServiceError>;
}

/// The real services.
pub(crate) struct AppBackend<'a>(pub &'a AppState);

#[async_trait]
impl Backend for AppBackend<'_> {
    async fn list_printers(&self, who: &Principal) -> Result<Vec<PrinterRecord>, ServiceError> {
        fleet::list_printers_for(self.0, who).await
    }

    async fn printer_status(
        &self,
        who: &Principal,
        printer: &PrinterId,
    ) -> Result<PrinterStatus, ServiceError> {
        fleet::printer_status(self.0, who, printer).await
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

    async fn queue_job(&self, who: &Principal, req: QueueRequest) -> Result<JobView, ServiceError> {
        jobs::queue_request(self.0, who, req).await
    }

    async fn slice(&self, who: &Principal, req: SliceRequest) -> Result<JobView, ServiceError> {
        slicing::slice(self.0, who, req).await
    }

    async fn get_slice(&self, who: &Principal, job: &JobId) -> Result<SliceView, ServiceError> {
        slicing::get_slice(self.0, who, job).await
    }

    async fn request_print(
        &self,
        who: &Principal,
        job: &JobId,
        best: Option<Best>,
    ) -> Result<JobView, ServiceError> {
        jobs::request_print_with(self.0, who, job, best).await
    }

    async fn route_job(&self, who: &Principal, job: &JobId) -> Result<Route, ServiceError> {
        jobs::route::for_job(self.0, who, job).await
    }

    async fn route_file(&self, who: &Principal, file_id: &str) -> Result<Route, ServiceError> {
        jobs::route::for_file(self.0, who, file_id).await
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

    async fn move_axes(
        &self,
        who: &Principal,
        printer: &PrinterId,
        req: MoveRequest,
    ) -> Result<SentCommand, ServiceError> {
        fleet::move_axes(self.0, who, printer, req).await
    }

    async fn query_printer(
        &self,
        who: &Principal,
        printer: &PrinterId,
        req: QueryRequest,
    ) -> Result<QueryAnswerView, ServiceError> {
        fleet::query::query_printer(self.0, who, printer, req).await
    }

    async fn get_settings(
        &self,
        _who: &Principal,
        target: Target,
    ) -> Result<SettingsRead, ServiceError> {
        let mut tx = self.0.db.read().await?;
        let doc = config::get(&mut tx, &target).await?;
        let marks = match &target {
            Target::Printer(p) => Some(setup::marks(&mut tx, p).await?),
            _ => None,
        };
        tx.rollback().await?;
        Ok(SettingsRead { doc, marks })
    }

    async fn update_printer_setup(
        &self,
        who: &Principal,
        req: SetupChange,
    ) -> Result<Vec<SetupResult>, ServiceError> {
        setup::update(self.0, who, req).await
    }

    async fn log_printer_event(
        &self,
        who: &Principal,
        ev: LogEvent,
    ) -> Result<LogEntry, ServiceError> {
        logbook::log_event(self.0, who, ev).await
    }

    async fn get_printer_log(
        &self,
        who: &Principal,
        printer: &PrinterId,
        filter: LogFilter,
    ) -> Result<LogPage, ServiceError> {
        logbook::get_log(self.0, who, printer, &filter).await
    }

    async fn decide_settings_request(
        &self,
        who: &Principal,
        agent: &AgentGrant,
        ask: SettingsAsk,
        changes: Map<String, Value>,
        reason: Option<String>,
    ) -> Result<SettingsVerdict, ServiceError> {
        let (target, printer) = match ask {
            SettingsAsk::Install => (Target::Install, None),
            SettingsAsk::Printer(p) => (Target::Printer(p.clone()), Some(p)),
            SettingsAsk::Grant(target) => {
                return grant_verdict(self.0, agent, &target, changes).await;
            }
        };
        let verdict = |key: String, outcome, proposal_id, secret| SettingsVerdict {
            key,
            outcome: Err(outcome),
            proposal_id,
            secret,
            invalid: None,
        };
        Ok(
            match setup::propose(self.0, who, &target, changes, reason).await? {
                Proposed::Stored { key, proposal_id } => {
                    let link = setup::link(printer.as_ref(), &key);
                    let reason = Reason::SettingsChangeRefused {
                        key: key.clone(),
                        link,
                    };
                    verdict(key, reason, Some(proposal_id), false)
                }
                Proposed::Secret { key } => {
                    let link = setup::link(printer.as_ref(), &key);
                    let reason = Reason::SettingsChangeRefused {
                        key: key.clone(),
                        link,
                    };
                    verdict(key, reason, None, true)
                }
                Proposed::NotProposable {
                    key,
                    reason,
                    invalid,
                } => SettingsVerdict {
                    invalid,
                    ..verdict(key, reason, None, false)
                },
                Proposed::Invalid(r) => {
                    let reason = Reason::InvalidSetting {
                        key: r.key.clone(),
                        code: r.code(),
                        detail: r.to_string(),
                    };
                    verdict(r.key, reason, None, false)
                }
            },
        )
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

    async fn create_design(
        &self,
        who: &Principal,
        req: designs::NewDesign,
    ) -> Result<designs::Shown, ServiceError> {
        designs::create(self.0, who, req).await
    }

    async fn list_designs(
        &self,
        who: &Principal,
        q: designs::ListDesigns,
    ) -> Result<Vec<Value>, ServiceError> {
        designs::list(self.0, who, q).await
    }

    async fn get_design(
        &self,
        who: &Principal,
        design_id: &str,
        version: Option<u32>,
    ) -> Result<designs::Shown, ServiceError> {
        designs::get(self.0, who, design_id, version).await
    }

    async fn design_schema(&self, who: &Principal) -> Result<Value, ServiceError> {
        designs::schema(who)
    }

    async fn answer_intake(
        &self,
        who: &Principal,
        design_id: &str,
        answers: Map<String, Value>,
    ) -> Result<designs::Shown, ServiceError> {
        designs::answer_intake(self.0, who, design_id, answers).await
    }

    async fn update_design(
        &self,
        who: &Principal,
        req: designs::Revision,
    ) -> Result<designs::Shown, designs::Error> {
        designs::update(self.0, who, req).await
    }

    async fn measure_model(
        &self,
        who: &Principal,
        req: designs::Measure,
    ) -> Result<Value, ServiceError> {
        designs::measure(self.0, who, req).await
    }

    async fn render_preview(
        &self,
        who: &Principal,
        design_id: &str,
        version: Option<u32>,
    ) -> Result<Value, ServiceError> {
        designs::preview(self.0, who, design_id, version).await
    }

    async fn abandon_design(
        &self,
        who: &Principal,
        design_id: &str,
    ) -> Result<designs::Shown, ServiceError> {
        designs::abandon(self.0, who, design_id).await
    }

    async fn compute_status(&self, who: &Principal) -> Result<Value, ServiceError> {
        designs::compute(self.0, who)
    }
}

/// The policy's answer to an agent asking to change a grant's fields: each
/// field in turn, the first refusal is the answer. Nothing is stored or
/// proposed (grants are the tray's).
async fn grant_verdict(
    app: &AppState,
    agent: &AgentGrant,
    target: &AgentId,
    changes: Map<String, Value>,
) -> Result<SettingsVerdict, ServiceError> {
    let actor = Actor::Agent(agent.clone());
    let mut tx = app.db.read().await?;
    let grant = grants::get(&mut tx, target)
        .await?
        .ok_or(ServiceError::NotFound("agent grant"))?;
    tx.rollback().await?;
    let mut verdict = SettingsVerdict {
        key: changes.keys().next().cloned().unwrap_or_default(),
        outcome: Ok(()),
        proposal_id: None,
        secret: false,
        invalid: None,
    };
    for (key, value) in changes {
        let d = refab_policy::decide_grant_change(&actor, &grant.grant, &key, value);
        if let Err(reason) = d.outcome {
            verdict.key = key;
            verdict.outcome = Err(reason);
            break;
        }
    }
    Ok(verdict)
}
