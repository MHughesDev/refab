//! Tests of the tool layer (mcp-tools spec; safety policy, "Human-only
//! actions" and "Agent-specific protections"; work package M1-13).
//!
//! Two kinds of backend: [`Fake`] stands in for the application services
//! and records which one each tool called with what (the schema and
//! service-call tests, the checks in front of every call); [`AppBackend`]
//! is the real one (S10, uploads, the allow-list on real printers, and the
//! S3 and S13 tests that need M1-10's job service).

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use refab_config::{AgentAccess, Scope};
use refab_policy::{Reason, SettingsLink};
use refab_protocol::events::TransportKind;
use refab_protocol::{CommandBody, DeviceId, Secret, Timestamp};
use serde_json::{Map, Value, json};

use super::backend::{Backend, SettingsAsk, SettingsRead, SettingsVerdict};
use super::*;
use crate::activity::Record;
use crate::clock::{Clock, FixedClock};
use crate::config::{ChangeRequest, SettingsDoc};
use crate::files::{NewFile, UploadUrl};
use crate::fleet::discovery::{AddFound, FoundPrinter, ScanResult};
use crate::fleet::logbook::{
    Author as LogAuthor, Counters, Kind as LogKind, LogEntry, LogEvent, LogFilter, LogPage,
    Source as LogSource,
};
use crate::fleet::profile::PrinterProfile;
use crate::fleet::query::{QueryAnswerView, QueryRequest};
use crate::fleet::relay::{CommandRelay, RelayError};
use crate::fleet::setup::{SetupChange, SetupResult};
use crate::fleet::{
    AddPrinter, Added, HomeRequest, MoveRequest, PrinterRecord, PrinterStatus, SentCommand,
    SetTemperatureRequest,
};
use crate::grants::NewGrant;
use crate::ids;
use crate::jobs::ApprovalNeed;
use crate::listen::testing::{TempDir, state};
use crate::principal::{AgentKind, Person, PersonVia};
use crate::projects::manifest::{
    self, Author, AuthorKind, FileEntry, FileFrom, JobEntry, Manifest, Note, Role, Status,
};
use crate::projects::{ListProjects, NewProject, PersonAction, Project, Summary};
use crate::secrets::MemorySecretStore;

// --- World -------------------------------------------------------------------

/// A bridge relay that accepts every command (the printer is "connected").
#[derive(Default)]
struct AcceptRelay;

#[async_trait]
impl CommandRelay for AcceptRelay {
    async fn send(
        &self,
        _device: &DeviceId,
        _printer: Option<&PrinterId>,
        _body: CommandBody,
    ) -> Result<(), RelayError> {
        Ok(())
    }
}

struct World {
    app: AppState,
    clock: Arc<FixedClock>,
    person: Person,
    assistant: AgentId,
    device: DeviceId,
    _dir: TempDir,
}

impl World {
    async fn new() -> World {
        let dir = TempDir::new("tools");
        let clock = Arc::new(FixedClock::new(
            Timestamp::from_unix_seconds(1_800_000_000).unwrap(),
        ));
        let mut app = state(&dir, clock.clone(), Arc::new(MemorySecretStore::default())).await;
        app.relay = Arc::new(AcceptRelay);
        let person = Person::new(PersonVia::Tray, app.install.person_id.clone());
        let mut tx = app.db.write().await.unwrap();
        let grants = crate::grants::list(&mut tx).await.unwrap();
        let device = crate::fleet::create_device(&mut tx, "Workshop PC", None)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let assistant = grants
            .iter()
            .find(|g| g.agent_kind() == AgentKind::Assistant)
            .unwrap()
            .grant
            .agent_id
            .clone();
        World {
            app,
            clock,
            person,
            assistant,
            device,
            _dir: dir,
        }
    }

    /// An outside agent's grant, as a person creates it in the tray. What
    /// it may do is the install's access level (ADR-0059).
    async fn grant(&self) -> AgentId {
        crate::grants::create(
            &self.app.db,
            &self.person,
            NewGrant::named("Claude Desktop"),
        )
        .await
        .unwrap()
        .grant
        .agent_id
    }

    /// The install's agent access level, as a person sets it (ADR-0059).
    async fn set_access(&self, level: AgentAccess) {
        crate::grants::set_access(&self.app.db, &self.person, level)
            .await
            .unwrap();
    }

    async fn change_grant(&self, agent: &AgentId, key: &str, value: Value) {
        let mut m = Map::new();
        m.insert(key.into(), value);
        crate::grants::change(&self.app.db, &self.person, agent, &m)
            .await
            .unwrap();
    }

    async fn add_printer(&self, name: &str) -> PrinterId {
        let req: AddPrinter = serde_json::from_value(json!({
            "device_id": self.device, "name": name, "driver": "marlin_usb",
            "connection": {"kind": "usb", "port": "COM3", "baud": 115200},
        }))
        .unwrap();
        let added = crate::fleet::add_printer(&self.app, &self.person, req)
            .await
            .unwrap();
        PrinterId::parse(&added.printer.printer_id).unwrap()
    }

    async fn settings(&self, target: Target) -> SettingsDoc {
        let mut tx = self.app.db.read().await.unwrap();
        let doc = crate::config::get(&mut tx, &target).await.unwrap();
        tx.rollback().await.unwrap();
        doc
    }

    async fn activity(&self) -> Vec<Record> {
        let mut tx = self.app.db.read().await.unwrap();
        let log = activity::recent(&mut tx, 500).await.unwrap();
        tx.rollback().await.unwrap();
        log
    }

    /// The `tool.called` entries, newest first.
    async fn tool_log(&self) -> Vec<Record> {
        self.activity()
            .await
            .into_iter()
            .filter(|e| e.action == "tool.called")
            .collect()
    }

    async fn real(
        &self,
        agent: &AgentId,
        tool: &str,
        input: Value,
    ) -> Result<ToolOutput, ToolError> {
        call(&self.app, agent, tool, input).await
    }

    async fn fake(
        &self,
        fake: &Fake,
        agent: &AgentId,
        tool: &str,
        input: Value,
    ) -> Result<ToolOutput, ToolError> {
        call_with(&self.app, fake, agent, tool, input).await
    }
}

// --- The fake services -------------------------------------------------------

fn ts() -> Timestamp {
    Timestamp::from_unix_seconds(1_800_000_000).unwrap()
}

fn new_job_id() -> JobId {
    JobId::parse(&ids::new_id("job")).unwrap()
}

fn new_file_id() -> String {
    ids::new_id("fil")
}

fn job_view(job: &JobId, printer: &PrinterId, state: JobState, by: &AgentId) -> JobView {
    JobView {
        job_id: job.clone(),
        printer_id: printer.clone(),
        file_id: new_file_id(),
        name: "cube.gcode".into(),
        state,
        pause_reason: None,
        reason: None,
        held: false,
        queue_position: (state == JobState::Queued).then_some(1),
        approval: (state == JobState::AwaitingApproval).then(|| ApprovalNeed {
            code: "over_auto_approve_limit".into(),
            message: "PETG needs an 80 °C bed, over the 70 °C auto-approve limit".into(),
        }),
        queued_by: ActorRef {
            kind: "agent",
            id: Some(by.to_string()),
        },
        created_at: ts(),
        updated_at: ts(),
        routing: crate::jobs::Routing::Fixed,
        routed: None,
        waiting_for: None,
        slice_profile_sha256: None,
    }
}

fn printer_record(printer: &PrinterId) -> PrinterRecord {
    PrinterRecord {
        printer_id: printer.to_string(),
        device_id: ids::device().to_string(),
        name: "Ender 3".into(),
        driver: "marlin_usb".into(),
        connection: json!({"kind": "usb", "port": "COM3"}),
        discovery_key: None,
        state: Some(json!({"status": "idle"})),
        local_settings: Some(json!({"allow_auto_approve": false})),
        telemetry: None,
        seen_at: None,
        identity_check: false,
        address_changed_to: None,
    }
}

/// Stands in for the application services: records each call (method and
/// arguments) and answers with fixed values about `printer`.
struct Fake {
    printer: PrinterId,
    agent: AgentId,
    calls: Mutex<Vec<(String, Value)>>,
    /// These methods answer `unavailable`, as the job service does until
    /// M1-10 lands.
    unavailable: Vec<&'static str>,
}

impl Fake {
    fn new(printer: &PrinterId, agent: &AgentId) -> Fake {
        Fake {
            printer: printer.clone(),
            agent: agent.clone(),
            calls: Mutex::new(Vec::new()),
            unavailable: Vec::new(),
        }
    }

    /// Record the call; `Err(unavailable)` if this method is set to fail.
    fn record(&self, method: &str, args: Value) -> Result<(), ServiceError> {
        self.calls.lock().unwrap().push((method.into(), args));
        if self.unavailable.contains(&method) {
            Err(crate::jobs::not_built())
        } else {
            Ok(())
        }
    }

    fn calls(&self) -> Vec<(String, Value)> {
        self.calls.lock().unwrap().clone()
    }

    fn route(&self) -> crate::jobs::routing::Route {
        crate::jobs::routing::Route {
            printer_id: Some(self.printer.clone()),
            candidates: vec![crate::jobs::routing::Candidate {
                printer_id: self.printer.clone(),
                name: "Ender 3".into(),
                eligible: true,
                reason: None,
                jobs_ahead: 0,
                can_start_now: true,
                last_finished_at: None,
            }],
        }
    }

    fn job(&self, method: &str, job: &JobId, state: JobState) -> Result<JobView, ServiceError> {
        self.record(method, json!({"job_id": job}))?;
        Ok(job_view(job, &self.printer, state, &self.agent))
    }
}

/// A `told` logbook entry by `agent`.
fn fake_entry(p: &PrinterId, agent: &AgentId) -> LogEntry {
    LogEntry {
        entry_id: ids::new_id("pev"),
        printer_id: p.to_string(),
        at: 1_800_000_000,
        recorded_at: 1_800_000_000,
        kind: LogKind::Levelled,
        text: "Relevelled after moving it".into(),
        source: LogSource::Told,
        author: LogAuthor {
            kind: "agent".into(),
            id: agent.to_string(),
            name: "Assistant".into(),
        },
        detected: None,
        question: None,
        answer: None,
        changes: Vec::new(),
        edited: None,
    }
}

fn agent_of(who: &Principal) -> Value {
    match who {
        Principal::Agent(a) => json!(a.agent_id()),
        Principal::Person(_) => json!("person"),
    }
}

#[async_trait]
impl Backend for Fake {
    async fn list_printers(&self, who: &Principal) -> Result<Vec<PrinterRecord>, ServiceError> {
        self.record("list_printers", json!({"who": agent_of(who)}))?;
        Ok(vec![printer_record(&self.printer)])
    }

    async fn printer_status(
        &self,
        who: &Principal,
        printer: &PrinterId,
    ) -> Result<PrinterStatus, ServiceError> {
        self.record(
            "printer_status",
            json!({"who": agent_of(who), "printer_id": printer}),
        )?;
        Ok(PrinterStatus {
            printer: printer_record(printer),
            current_job: None,
            camera: false,
        })
    }

    async fn printer_profile(
        &self,
        who: &Principal,
        printer: &PrinterId,
    ) -> Result<PrinterProfile, ServiceError> {
        self.record(
            "printer_profile",
            json!({"who": agent_of(who), "printer_id": printer}),
        )?;
        let view = refab_config::LayerStack::new(vec![
            refab_config::Layer::new(Scope::Install),
            refab_config::Layer::new(Scope::Bridge),
            refab_config::Layer::new(Scope::Printer),
        ])
        .unwrap()
        .resolve()
        .view_json(refab_config::View::Printer);
        let view: refab_config::ResolvedPrinter = serde_json::from_value(view).unwrap();
        Ok(PrinterProfile {
            printer_id: printer.to_string(),
            profile: view.effective_profile(),
        })
    }

    async fn scan_for_printers(&self, who: &Principal) -> Result<ScanResult, ServiceError> {
        self.record("scan_for_printers", json!({"who": agent_of(who)}))?;
        Ok(ScanResult {
            found: vec![FoundPrinter {
                device_id: ids::device().to_string(),
                discovery_key: "usb:COM3".into(),
                transport: TransportKind::Usb,
                driver: Some("marlin_usb".into()),
                name: Some("USB-SERIAL CH340".into()),
                model: None,
                address: Some("COM3".into()),
                source: Some(crate::fleet::discovery::FoundSource::Usb),
                needs_key: None,
                checked: None,
                added_printer_id: None,
            }],
            note: None,
        })
    }

    async fn add_found_printer(
        &self,
        who: &Principal,
        req: AddFound,
    ) -> Result<Added, ServiceError> {
        self.record(
            "add_found_printer",
            json!({"who": agent_of(who), "device_id": req.device_id, "discovery_key": req.discovery_key, "name": req.name}),
        )?;
        Ok(Added {
            printer: printer_record(&ids::printer()),
            access_code_relayed: false,
        })
    }

    async fn create_upload(
        &self,
        who: &Principal,
        req: NewFile,
    ) -> Result<UploadUrl, ServiceError> {
        self.record(
            "create_upload",
            json!({"who": agent_of(who), "kind": req.kind, "name": req.name, "content_type": req.content_type}),
        )?;
        Ok(UploadUrl {
            file_id: new_file_id(),
            url: Secret::new(format!(
                "http://127.0.0.1:47100/v1/uploads/{}",
                "ab".repeat(32)
            )),
            expires_at: ts(),
        })
    }

    async fn queue_job(&self, who: &Principal, req: QueueRequest) -> Result<JobView, ServiceError> {
        self.record(
            "queue_job",
            json!({"who": agent_of(who), "printer_id": req.printer_id, "printer": req.printer,
                   "file_id": req.file_id, "name": req.name}),
        )?;
        Ok(job_view(
            &new_job_id(),
            req.printer_id.as_ref().unwrap_or(&self.printer),
            JobState::Ready,
            &self.agent,
        ))
    }

    async fn slice(
        &self,
        who: &Principal,
        req: crate::slicing::SliceRequest,
    ) -> Result<JobView, ServiceError> {
        self.record(
            "slice",
            json!({"who": agent_of(who), "printer_id": req.printer_id, "printer": req.printer,
                   "file_id": req.file_id,
                   "design_id": req.design_id, "version": req.version, "piece": req.piece,
                   "name": req.name, "material": req.material, "quality": req.quality}),
        )?;
        Ok(job_view(
            &new_job_id(),
            req.printer_id.as_ref().unwrap_or(&self.printer),
            JobState::Slicing,
            &self.agent,
        ))
    }

    async fn get_slice(
        &self,
        _who: &Principal,
        job: &JobId,
    ) -> Result<crate::slicing::SliceView, ServiceError> {
        let view = self.job("get_slice", job, JobState::Ready)?;
        Ok(crate::slicing::SliceView {
            job: view,
            slice: Some(crate::slicing::SliceResult {
                state: "done".into(),
                source: crate::slicing::SliceSource {
                    kind: "file".into(),
                    design_id: None,
                    version: None,
                    piece: None,
                    file_id: new_file_id(),
                },
                slicer: Some(crate::slicing::SlicerRef {
                    name: "prusaslicer".into(),
                    version: "2.8.1".into(),
                }),
                profile: Some("Refab: 220×220×250 mm, 0.4 mm nozzle, PLA standard".into()),
                material: Some("PLA".into()),
                quality: Some("standard".into()),
                print_time_s: Some(723),
                filament_g: Some(3.71),
                filament_mm: Some(1234.56),
                nozzle_c: Some(210.0),
                bed_c: Some(60.0),
                layer_height_mm: Some(0.2),
                gcode_file_id: Some(new_file_id()),
                warnings: Vec::new(),
                error: None,
            }),
        })
    }

    async fn request_print(
        &self,
        _who: &Principal,
        job: &JobId,
        best: Option<crate::jobs::Best>,
    ) -> Result<JobView, ServiceError> {
        self.record("request_print", json!({"job_id": job, "printer": best}))?;
        Ok(job_view(
            job,
            &self.printer,
            JobState::AwaitingApproval,
            &self.agent,
        ))
    }

    async fn route_job(
        &self,
        _who: &Principal,
        job: &JobId,
    ) -> Result<crate::jobs::routing::Route, ServiceError> {
        self.record("route_job", json!({"job_id": job}))?;
        Ok(self.route())
    }

    async fn route_file(
        &self,
        _who: &Principal,
        file_id: &str,
    ) -> Result<crate::jobs::routing::Route, ServiceError> {
        self.record("route_file", json!({"file_id": file_id}))?;
        Ok(self.route())
    }

    async fn get_job(&self, _who: &Principal, job: &JobId) -> Result<JobView, ServiceError> {
        self.job("get_job", job, JobState::Queued)
    }

    async fn list_jobs(
        &self,
        who: &Principal,
        filter: ListJobs,
    ) -> Result<Vec<JobView>, ServiceError> {
        self.record(
            "list_jobs",
            json!({"who": agent_of(who), "printer_id": filter.printer_id, "active_only": filter.active_only, "limit": filter.limit}),
        )?;
        Ok(vec![job_view(
            &new_job_id(),
            &self.printer,
            JobState::Printing,
            &self.agent,
        )])
    }

    async fn cancel_job(&self, _who: &Principal, job: &JobId) -> Result<JobView, ServiceError> {
        self.job("cancel_job", job, JobState::Cancelled)
    }

    async fn pause_job(&self, _who: &Principal, job: &JobId) -> Result<JobView, ServiceError> {
        self.job("pause_job", job, JobState::Printing)
    }

    async fn resume_job(&self, _who: &Principal, job: &JobId) -> Result<JobView, ServiceError> {
        self.job("resume_job", job, JobState::Paused)
    }

    async fn set_temperature(
        &self,
        who: &Principal,
        printer: &PrinterId,
        req: SetTemperatureRequest,
    ) -> Result<SentCommand, ServiceError> {
        self.record(
            "set_temperature",
            json!({"who": agent_of(who), "printer_id": printer, "heater": req.heater, "index": req.index, "target_c": req.target_c}),
        )?;
        Ok(SentCommand::SetTemperature {
            heater: req.heater,
            index: req.index,
            target_c: req.target_c,
        })
    }

    async fn home(
        &self,
        who: &Principal,
        printer: &PrinterId,
        req: HomeRequest,
    ) -> Result<SentCommand, ServiceError> {
        self.record(
            "home",
            json!({"who": agent_of(who), "printer_id": printer, "axes": req.axes}),
        )?;
        Ok(SentCommand::Home { axes: req.axes })
    }

    async fn move_axes(
        &self,
        who: &Principal,
        printer: &PrinterId,
        req: MoveRequest,
    ) -> Result<SentCommand, ServiceError> {
        self.record(
            "move_axes",
            json!({"who": agent_of(who), "printer_id": printer, "x_mm": req.x_mm, "y_mm": req.y_mm, "z_mm": req.z_mm, "feedrate_mm_min": req.feedrate_mm_min}),
        )?;
        Ok(SentCommand::Move {
            x_mm: req.x_mm,
            y_mm: req.y_mm,
            z_mm: req.z_mm,
            feedrate_mm_min: req.feedrate_mm_min,
        })
    }

    async fn query_printer(
        &self,
        who: &Principal,
        printer: &PrinterId,
        req: QueryRequest,
    ) -> Result<QueryAnswerView, ServiceError> {
        self.record(
            "query_printer",
            json!({"who": agent_of(who), "printer_id": printer, "query": req.query}),
        )?;
        let data = json!({"x_mm": 0.0, "y_mm": 0.0, "z_mm": 0.0});
        Ok(QueryAnswerView {
            query: req.query,
            data: data.as_object().cloned().unwrap(),
            lines: vec!["X:0.00 Y:0.00 Z:0.00 E:0.00 Count X:0 Y:0 Z:0".into()],
            truncated: false,
        })
    }

    async fn get_settings(
        &self,
        who: &Principal,
        target: Target,
    ) -> Result<SettingsRead, ServiceError> {
        self.record(
            "get_settings",
            json!({"who": agent_of(who), "scope": target.scope_name(), "id": target.scope_id()}),
        )?;
        Ok(SettingsRead {
            doc: SettingsDoc {
                scope: target.scope_name(),
                id: target.scope_id(),
                version: 3,
                layer: Map::new(),
                resolved: json!({"approval_mode": "always_ask"}),
                violations: Vec::new(),
                local: Some(json!({"allow_auto_approve": false})),
            },
            marks: Some(Map::new()),
        })
    }

    async fn decide_settings_request(
        &self,
        who: &Principal,
        agent: &refab_config::AgentGrant,
        ask: SettingsAsk,
        changes: Map<String, Value>,
        reason: Option<String>,
    ) -> Result<SettingsVerdict, ServiceError> {
        self.record(
            "decide_settings_request",
            json!({"who": agent_of(who), "grant": agent.agent_id, "ask": format!("{ask:?}"), "changes": changes, "reason": reason}),
        )?;
        let key = changes.keys().next().cloned().unwrap_or_default();
        Ok(SettingsVerdict {
            key: key.clone(),
            outcome: Err(Reason::SettingsChangeRefused {
                key: key.clone(),
                link: SettingsLink {
                    scope: Scope::Printer,
                    printer: Some(self.printer.clone()),
                    agent: None,
                    key,
                },
            }),
            proposal_id: None,
            secret: false,
            invalid: None,
        })
    }

    async fn update_printer_setup(
        &self,
        who: &Principal,
        req: SetupChange,
    ) -> Result<Vec<SetupResult>, ServiceError> {
        self.record(
            "update_printer_setup",
            json!({"who": agent_of(who), "printer_ids": req.printer_ids, "changes": req.changes, "reason": req.reason, "entry_id": req.entry_id}),
        )?;
        Ok(req
            .printer_ids
            .iter()
            .map(|p| SetupResult {
                printer_id: p.to_string(),
                version: 4,
                entry_id: ids::new_id("pev"),
                writes: req
                    .changes
                    .iter()
                    .map(|(k, v)| crate::fleet::logbook::SetupWrite {
                        version: 4,
                        key: k.clone(),
                        before: Value::Null,
                        after: v.clone(),
                        undone: false,
                    })
                    .collect(),
            })
            .collect())
    }

    async fn log_printer_event(
        &self,
        who: &Principal,
        ev: LogEvent,
    ) -> Result<LogEntry, ServiceError> {
        self.record(
            "log_printer_event",
            json!({"who": agent_of(who), "printer_id": ev.printer_id, "entry_id": ev.entry_id, "kind": ev.kind, "source": ev.source, "text": ev.text, "answer": ev.answer}),
        )?;
        Ok(fake_entry(&self.printer, &self.agent))
    }

    async fn get_printer_log(
        &self,
        who: &Principal,
        printer: &PrinterId,
        filter: LogFilter,
    ) -> Result<LogPage, ServiceError> {
        self.record(
            "get_printer_log",
            json!({"who": agent_of(who), "printer_id": printer, "kinds": filter.kinds, "open_questions": filter.open_questions, "limit": filter.limit}),
        )?;
        Ok(LogPage {
            entries: vec![fake_entry(printer, &self.agent)],
            counters: Counters {
                prints_since_levelling: Some(3),
                nozzle_hours: Some(12.5),
                prints_since_nozzle_change: Some(7),
                days_since_cleaned: None,
            },
            due: vec!["relevel"],
            next_before: None,
        })
    }

    async fn activity(&self, who: &Principal, limit: u32) -> Result<Vec<Record>, ServiceError> {
        self.record("activity", json!({"who": agent_of(who), "limit": limit}))?;
        Ok(vec![Record {
            activity_id: ids::new_id("act"),
            at: 1_800_000_000,
            actor_kind: "agent".into(),
            actor_id: Some(self.agent.to_string()),
            action: "tool.called".into(),
            printer_id: Some(self.printer.to_string()),
            subject: Some("list_printers".into()),
            result: "ok".into(),
            detail: json!({"tool": "list_printers", "code": "ok"}),
        }])
    }

    async fn list_projects(
        &self,
        who: &Principal,
        q: ListProjects,
    ) -> Result<Vec<Summary>, ServiceError> {
        self.record(
            "list_projects",
            json!({"who": agent_of(who), "status": q.status, "limit": q.limit}),
        )?;
        Ok(vec![Summary {
            project_id: ids::new_id("prj"),
            name: "Amplifier knob".into(),
            status: Status::Active,
            designs: 0,
            files: 1,
            jobs: 0,
            notes: 1,
            bytes_total: 2048,
            thumbnail_file_id: None,
            updated_at: ts(),
            needs_attention: None,
        }])
    }

    async fn get_project(
        &self,
        who: &Principal,
        project_id: &str,
    ) -> Result<Project, ServiceError> {
        self.record(
            "get_project",
            json!({"who": agent_of(who), "project_id": project_id}),
        )?;
        Ok(fake_project(project_id, &self.agent))
    }

    async fn create_project(
        &self,
        who: &Principal,
        req: NewProject,
    ) -> Result<Project, ServiceError> {
        self.record(
            "create_project",
            json!({"who": agent_of(who), "name": req.name, "file_ids": req.file_ids, "note": req.note}),
        )?;
        Ok(fake_project(&ids::new_id("prj"), &self.agent))
    }

    async fn add_project_note(
        &self,
        who: &Principal,
        project_id: &str,
        text: String,
    ) -> Result<Note, ServiceError> {
        self.record(
            "add_project_note",
            json!({"who": agent_of(who), "project_id": project_id, "text": text}),
        )?;
        Ok(fake_note(&self.agent))
    }

    async fn request_project_change(
        &self,
        who: &Principal,
        action: PersonAction,
        project_id: Option<&str>,
    ) -> (ServiceError, Value) {
        let _ = self.record(
            "request_project_change",
            json!({"who": agent_of(who), "action": action, "project_id": project_id}),
        );
        crate::projects::request_change(action, project_id)
    }

    async fn search_setup_guides(
        &self,
        who: &Principal,
        req: guides::GuideSearch,
    ) -> Result<Vec<guides::GuideSummary>, ServiceError> {
        self.record(
            "search_setup_guides",
            json!({
                "who": agent_of(who), "query": req.query, "printer_id": req.printer_id,
                "topic": req.topic, "limit": req.limit,
            }),
        )?;
        Ok(guides::library()
            .search(&req.query, None, req.topic, req.limit)
            .into_iter()
            .map(guides::GuideSummary::from)
            .collect())
    }

    async fn read_setup_guide(
        &self,
        who: &Principal,
        guide_id: &str,
        section: Option<&str>,
    ) -> Result<guides::GuideText, ServiceError> {
        self.record(
            "read_setup_guide",
            json!({"who": agent_of(who), "guide_id": guide_id, "section": section}),
        )?;
        guides::read(guide_id, section)
    }

    async fn create_design(
        &self,
        who: &Principal,
        req: designs::NewDesign,
    ) -> Result<designs::Shown, ServiceError> {
        self.record(
            "create_design",
            json!({
                "who": agent_of(who), "name": req.name, "source": designs::machine::source_str(req.source),
                "printer_id": req.printer_id, "project_id": req.project_id,
            }),
        )?;
        Ok(fake_design(None))
    }

    async fn list_designs(
        &self,
        who: &Principal,
        q: designs::ListDesigns,
    ) -> Result<Vec<Value>, ServiceError> {
        self.record(
            "list_designs",
            json!({"who": agent_of(who), "active_only": q.active_only, "limit": q.limit}),
        )?;
        Ok(vec![fake_design(None).design])
    }

    async fn get_design(
        &self,
        who: &Principal,
        design_id: &str,
        version: Option<u32>,
    ) -> Result<designs::Shown, ServiceError> {
        self.record(
            "get_design",
            json!({"who": agent_of(who), "design_id": design_id, "version": version}),
        )?;
        Ok(fake_design(None))
    }

    async fn design_schema(&self, who: &Principal) -> Result<Value, ServiceError> {
        self.record("design_schema", json!({"who": agent_of(who)}))?;
        Ok(designs::guide::schema_answer().clone())
    }

    async fn answer_intake(
        &self,
        who: &Principal,
        design_id: &str,
        answers: Map<String, Value>,
    ) -> Result<designs::Shown, ServiceError> {
        self.record(
            "answer_intake",
            json!({"who": agent_of(who), "design_id": design_id, "answers": answers}),
        )?;
        Ok(fake_design(None))
    }

    async fn update_design(
        &self,
        who: &Principal,
        req: designs::Revision,
    ) -> Result<designs::Shown, designs::Error> {
        self.record(
            "update_design",
            json!({
                "who": agent_of(who), "design_id": req.design_id, "base_version": req.base_version,
                "parameters": req.parameters,
            }),
        )?;
        Ok(fake_design(Some(1)))
    }

    async fn measure_model(
        &self,
        who: &Principal,
        req: designs::Measure,
    ) -> Result<Value, ServiceError> {
        self.record(
            "measure_model",
            json!({"who": agent_of(who), "design_id": req.design_id, "target": req.target}),
        )?;
        Ok(json!({
            "target": req.target,
            "version": null,
            "results": [{"kind": "bounding_box", "min": [0.0, 0.0, 0.0], "max": [40.0, 20.0, 5.0], "size": [40.0, 20.0, 5.0]}],
        }))
    }

    async fn render_preview(
        &self,
        who: &Principal,
        design_id: &str,
        version: Option<u32>,
    ) -> Result<Value, ServiceError> {
        self.record(
            "render_preview",
            json!({"who": agent_of(who), "design_id": design_id, "version": version}),
        )?;
        Ok(json!({
            "design_id": design_id,
            "version": 1,
            "version_id": ids::new_id("dsv"),
            "version_state": "built",
            "glb_file_id": ids::new_id("fil"),
            "renders": [],
            "key_dimensions": [],
            "bounding_box_mm": {"x": 40.0, "y": 20.0, "z": 5.0},
            "target_printer_id": null,
            "fits_target": null,
            "pieces": 0,
        }))
    }

    async fn abandon_design(
        &self,
        who: &Principal,
        design_id: &str,
    ) -> Result<designs::Shown, ServiceError> {
        self.record(
            "abandon_design",
            json!({"who": agent_of(who), "design_id": design_id}),
        )?;
        Ok(fake_design(None))
    }

    async fn compute_status(&self, who: &Principal) -> Result<Value, ServiceError> {
        self.record("compute_status", json!({"who": agent_of(who)}))?;
        let status = crate::workers::compute::status(
            false,
            &crate::workers::compute::Detection::default(),
            None,
            None,
            crate::workers::compute::WorkersView {
                running: 0,
                queued: 0,
            },
        );
        Ok(serde_json::to_value(status).unwrap())
    }
}

/// A design in intake, made from a description, as the service shows it;
/// with `version`, a first version being built too.
fn fake_design(version: Option<u32>) -> designs::Shown {
    use designs::machine::{ActorKind, Source, State, VersionState};
    use designs::store::{Actor, DesignData, DesignRow, VersionData, VersionRow};
    let actor = Actor {
        kind: ActorKind::Agent,
        id: Some(ids::new_id("agt")),
    };
    let row = DesignRow {
        design_id: ids::new_id("dsn"),
        project_id: ids::new_id("prj"),
        state: if version.is_some() {
            State::Modeling
        } else {
            State::Intake
        },
        d: DesignData {
            name: "Shelf bracket".into(),
            source: Source::Description,
            description: Some("An L-bracket for a 20 mm shelf".into()),
            model_file_id: None,
            state_reason: None,
            prior_state: None,
            answers: Map::new(),
            scale_bar_mm: None,
            scan: None,
            scan_cad_mesh: None,
            scan_tier: None,
            scan_pipeline: None,
            fell_back: false,
            run: None,
            created_by: actor.clone(),
        },
        created_at: 1_800_000_000,
        updated_at: 1_800_000_000,
    };
    let versions: Vec<VersionRow> = version
        .map(|n| VersionRow {
            version_id: ids::new_id("dsv"),
            design_id: row.design_id.clone(),
            version: n,
            state: VersionState::Building,
            v: VersionData {
                parent_version: None,
                change_kind: "document".into(),
                change_summary: "First version".into(),
                document: json!({}),
                document_sha256: "0".repeat(64),
                document_file_id: ids::new_id("fil"),
                files: Default::default(),
                renders: Vec::new(),
                key_dimensions: Vec::new(),
                bounding_box_mm: None,
                volume_mm3: None,
                target: None,
                fits_target: None,
                pieces: Vec::new(),
                warnings: Vec::new(),
                errors: Vec::new(),
                approved: None,
                run_id: None,
                created_by: actor.clone(),
            },
            created_at: 1_800_000_000,
        })
        .into_iter()
        .collect();
    designs::Shown {
        design: designs::view::design(&row, &versions, 0, None),
        version: versions.last().map(designs::view::version),
        summary: designs::view::summary(&row),
    }
}

fn fake_note(agent: &AgentId) -> Note {
    Note {
        note_id: ids::new_id("nte"),
        author: Author {
            kind: AuthorKind::Agent,
            id: agent.to_string(),
            name: "Refab Assistant".into(),
        },
        text: "The shaft is a 6 mm D-shaft.".into(),
        imported: false,
        created_at: ts(),
        updated_at: ts(),
    }
}

/// A project with one file, one job and one note, as the services answer.
fn fake_project(project_id: &str, agent: &AgentId) -> Project {
    let mut m = Manifest::new(project_id.into(), "Amplifier knob".into(), ts());
    m.files.push(FileEntry {
        file_id: ids::new_id("fil"),
        role: Role::Model,
        path: "models/knob.stl".into(),
        sha256: "0".repeat(64),
        bytes: 1024,
        media_type: "model/stl".into(),
        created_by: manifest::Actor {
            kind: manifest::ActorKind::Agent,
            id: Some(agent.to_string()),
        },
        created_at: ts(),
        from: FileFrom::upload(),
    });
    m.jobs.push(JobEntry {
        job_id: ids::new_id("job"),
        name: "Knob".into(),
        printer_id: ids::new_id("prn"),
        printer_name: Some("Ender 3".into()),
        state: "completed".into(),
        design_id: None,
        version: None,
        piece: None,
        gcode_file_id: None,
        created_at: ts(),
        updated_at: ts(),
    });
    m.notes.push(fake_note(agent));
    Project {
        manifest: m,
        bytes_total: 2048,
    }
}

fn def(name: &str) -> &'static ToolDef {
    registry().iter().find(|d| d.name == name).unwrap()
}

// --- Registry ----------------------------------------------------------------

/// The slice's tools and their scopes (mcp-tools spec, Tools). A change
/// here is a change to what agents can do: the spec changes first.
#[test]
fn tool_registry_is_stable() {
    let got: Vec<(&str, Value)> = registry()
        .iter()
        .map(|d| (d.name, serde_json::to_value(d.scope).unwrap()))
        .collect();
    let want = vec![
        ("list_printers", json!("view")),
        ("get_printer_status", json!("view")),
        ("get_printer_profile", json!("view")),
        ("scan_for_printers", json!("prepare")),
        ("add_printer", json!("prepare")),
        ("upload_file", json!("design")),
        ("queue_job", json!("prepare")),
        ("request_print", json!("print")),
        ("pick_best_printer", json!("prepare")),
        ("get_job", json!("view")),
        ("list_jobs", json!("view")),
        ("cancel_job", json!("control")),
        ("pause_job", json!("control")),
        ("resume_job", json!("control")),
        ("set_temperature", json!("control")),
        ("home", json!("control")),
        ("move_axes", json!("control")),
        ("query_printer", json!("view")),
        ("get_settings", json!("view")),
        ("request_settings_change", json!("view")),
        ("get_activity_log", json!("view")),
        ("update_printer_setup", json!("prepare")),
        ("log_printer_event", json!("prepare")),
        ("get_printer_log", json!("view")),
        ("list_projects", json!("view")),
        ("get_project", json!("view")),
        ("create_project", json!("design")),
        ("add_project_note", json!("design")),
        ("request_project_change", json!("view")),
        ("search_setup_guides", json!("view")),
        ("read_setup_guide", json!("view")),
        ("create_design", json!("design")),
        ("list_designs", json!("view")),
        ("get_design", json!("view")),
        ("get_design_schema", json!("view")),
        ("answer_intake", json!("design")),
        ("update_design", json!("design")),
        ("measure_model", json!("design")),
        ("render_preview", json!("design")),
        ("abandon_design", json!("design")),
        ("get_compute_status", json!("view")),
        ("slice", json!("prepare")),
        ("get_slice", json!("view")),
    ];
    assert_eq!(got, want);
    for d in registry() {
        assert!(!d.description.is_empty(), "{}", d.name);
        assert_eq!(d.input_schema["type"], "object", "{}", d.name);
        assert_eq!(
            d.input_schema["additionalProperties"],
            json!(false),
            "{}",
            d.name
        );
    }
}

/// No tool approves, denies, confirms a bed is clear, resumes after a
/// fault, stops a printer, works the kill switch, reads or writes a secret,
/// writes a setting or a grant, pairs a phone or touches an account (safety
/// policy, "Human-only actions"). Checked by name, and by scope: every tool
/// is one the spec's table lists with that scope, and the two settings
/// tools hold `view` only, so no grant scope lets an agent write settings.
/// `resume_job` (Control) is the one name with "resume" in it: it resumes
/// after a plain pause only, and a fault resume through it is `needs_human`
/// (`agent_fault_resume_needs_human`, in the job tests).
#[test]
fn registry_has_no_human_only_tool() {
    let forbidden = [
        "approve",
        "deny",
        "bed",
        "clear",
        "fault",
        "stop",
        "kill",
        "secret",
        "access_code",
        "api_key",
        "token",
        "password",
        "credential",
        "grant",
        "scope",
        "permission",
        "pair",
        "phone",
        "account",
        "set_setting",
        "update_setting",
        "change_setting",
        "save_setting",
        "write_setting",
        "approval_mode",
        "auto_approve",
        "emergency",
    ];
    for d in registry() {
        for word in forbidden {
            assert!(
                !d.name.contains(word),
                "{} looks like a human-only action ({word})",
                d.name
            );
        }
    }
    // By scope: the spec's table, nothing else (mcp-tools spec, Tools).
    let spec: &[(&str, GrantScope)] = &[
        ("list_printers", GrantScope::View),
        ("get_printer_status", GrantScope::View),
        ("get_printer_profile", GrantScope::View),
        ("get_fleet_status", GrantScope::View),
        ("list_jobs", GrantScope::View),
        ("get_job", GrantScope::View),
        ("upload_file", GrantScope::Design),
        ("upload_model", GrantScope::Design),
        ("slice", GrantScope::Prepare),
        ("pick_best_printer", GrantScope::Prepare),
        ("queue_job", GrantScope::Prepare),
        ("request_print", GrantScope::Print),
        ("save_calibration", GrantScope::Prepare),
        ("scan_for_printers", GrantScope::Prepare),
        ("add_printer", GrantScope::Prepare),
        ("pause_job", GrantScope::Control),
        ("resume_job", GrantScope::Control),
        ("cancel_job", GrantScope::Control),
        ("set_temperature", GrantScope::Control),
        ("home", GrantScope::Control),
        ("move_axes", GrantScope::Control),
        ("query_printer", GrantScope::View),
        ("get_activity_log", GrantScope::View),
        ("get_settings", GrantScope::View),
        ("request_settings_change", GrantScope::View),
        // The design tools (mcp-tools spec, "Design tools").
        ("create_design", GrantScope::Design),
        ("list_designs", GrantScope::View),
        ("get_design", GrantScope::View),
        ("get_design_schema", GrantScope::View),
        ("answer_intake", GrantScope::Design),
        ("update_design", GrantScope::Design),
        ("measure_model", GrantScope::Design),
        ("render_preview", GrantScope::Design),
        ("abandon_design", GrantScope::Design),
        ("get_compute_status", GrantScope::View),
        // The project tools (mcp-tools spec, "Design tools").
        ("list_projects", GrantScope::View),
        ("get_project", GrantScope::View),
        ("create_project", GrantScope::Design),
        ("add_project_note", GrantScope::Design),
        ("request_project_change", GrantScope::View),
        // The set-up and logbook tools (mcp-tools spec, ADR-0037).
        ("update_printer_setup", GrantScope::Prepare),
        ("log_printer_event", GrantScope::Prepare),
        ("get_printer_log", GrantScope::View),
        ("search_setup_guides", GrantScope::View),
        ("read_setup_guide", GrantScope::View),
        ("get_slice", GrantScope::View),
    ];
    for d in registry() {
        assert!(
            spec.contains(&(d.name, d.scope)),
            "{} ({:?}) is not in the spec's tool table",
            d.name,
            d.scope
        );
    }
    // `get_settings` and `request_settings_change` hold `view`; the one
    // tool that writes settings, `update_printer_setup` (`prepare`), writes
    // only set-up keys (`agent_cannot_write_any_safety_key`).
    assert_eq!(def("get_settings").scope, GrantScope::View);
    assert_eq!(def("request_settings_change").scope, GrantScope::View);
    assert_eq!(def("update_printer_setup").scope, GrantScope::Prepare);
    // The only tool that resumes is `resume_job` (Control), never a fault
    // resume (ADR-0023): no other name says "resume".
    for d in registry() {
        assert!(
            d.name == "resume_job" || !d.name.contains("resume"),
            "{} looks like a resume tool",
            d.name
        );
    }
    assert_eq!(def("resume_job").scope, GrantScope::Control);
    assert!(def("resume_job").description.contains("only a person"));
}

/// No schema has a field named like a secret, and an input carrying one is
/// `bad_input` before any service is called (mcp-tools spec, Behavior).
#[tokio::test]
async fn secret_never_accepted_as_argument() {
    fn field_names(schema: &Value, out: &mut Vec<String>) {
        if let Value::Object(obj) = schema {
            if let Some(Value::Object(props)) = obj.get("properties") {
                for (k, v) in props {
                    out.push(k.clone());
                    field_names(v, out);
                }
            }
            for (k, v) in obj {
                if k != "properties" {
                    field_names(v, out);
                }
            }
        }
    }
    for d in registry() {
        let mut names = Vec::new();
        field_names(&d.input_schema, &mut names);
        field_names(&d.output_schema, &mut names);
        for n in names {
            let n = n.to_lowercase();
            for word in [
                "access_code",
                "api_key",
                "apikey",
                "token",
                "password",
                "secret",
                "credential",
            ] {
                assert!(!n.contains(word), "{}: field {n}", d.name);
            }
        }
    }

    let w = World::new().await;
    let p = w.add_printer("Ender 3").await;
    let fake = Fake::new(&p, &w.assistant);
    for (tool, mut input) in [
        ("list_printers", json!({})),
        ("get_printer_status", json!({"printer_id": p})),
        ("upload_file", json!({"name": "a.stl", "kind": "mesh"})),
        ("get_settings", json!({"printer_id": p})),
    ] {
        for field in ["access_code", "api_key", "token", "password"] {
            input[field] = json!("hunter2-secret-value");
            let err = w
                .fake(&fake, &w.assistant, tool, input.clone())
                .await
                .unwrap_err();
            assert_eq!(err.code, "bad_input", "{tool} with {field}");
            assert!(!err.message.contains("hunter2"), "never echoed");
            input.as_object_mut().unwrap().remove(field);
        }
    }
    assert!(fake.calls().is_empty(), "no service was called");
    let log = serde_json::to_string(&w.activity().await).unwrap();
    assert!(!log.contains("hunter2"), "never logged");
}

/// Every keyword and pattern in every schema is one the validator checks,
/// so no part of a schema is silently ignored.
#[test]
fn every_schema_keyword_is_supported() {
    let doc = schema::document();
    let mut used = Vec::new();
    schema::keywords(&json!({"$defs": doc["$defs"]}), &mut used);
    for d in registry() {
        schema::keywords(&d.input_schema, &mut used);
        schema::keywords(&d.output_schema, &mut used);
    }
    for k in &used {
        assert!(
            schema::SUPPORTED.contains(&k.as_str()),
            "unsupported keyword {k}"
        );
    }
    fn patterns(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::Object(o) => {
                if let Some(Value::String(p)) = o.get("pattern") {
                    out.push(p.clone());
                }
                o.values().for_each(|x| patterns(x, out));
            }
            Value::Array(a) => a.iter().for_each(|x| patterns(x, out)),
            _ => {}
        }
    }
    let mut ps = Vec::new();
    patterns(doc, &mut ps);
    assert!(!ps.is_empty());
    for p in ps {
        assert!(schema::pattern_supported(&p), "unsupported pattern {p}");
    }
}

/// The JSON blocks of one schema section of the spec, by heading.
fn spec_blocks(spec: &str, section: &str) -> std::collections::BTreeMap<String, Value> {
    let section = spec
        .split(&format!("\n## {section}\n"))
        .nth(1)
        .unwrap_or_else(|| panic!("the spec has a \"{section}\" section"));
    let section = section.split("\n## ").next().unwrap();
    let mut blocks = std::collections::BTreeMap::new();
    let mut heading = String::new();
    let mut lines = section.lines();
    while let Some(line) = lines.next() {
        if let Some(h) = line.strip_prefix("#### ") {
            heading = h.trim_matches('`').to_owned();
        } else if line.trim() == "```json" {
            let body: Vec<&str> = lines.by_ref().take_while(|l| l.trim() != "```").collect();
            let v: Value = serde_json::from_str(&body.join("\n"))
                .unwrap_or_else(|e| panic!("{heading}: invalid JSON in the spec: {e}"));
            blocks.insert(heading.clone(), v);
        }
    }
    blocks
}

/// Every design tool the spec defines is served now: the design tools
/// (P1-09), the project tools (P1-13) and `slice` and `get_slice` (P1-10).
const NOT_SERVED_YET: &[&str] = &[];

/// The schemas are the spec's, word for word (mcp-tools spec, "Slice
/// tools: schemas", "Design tools: schemas" and "Set-up and logbook tools:
/// schemas"): each served tool's JSON block, and the shared definitions of
/// every section merged into one `$defs`. Every tool block in the spec is served or named as served by a
/// later package, and nothing is served that the spec does not define.
#[test]
fn schemas_match_spec() {
    // Windows checkouts may turn the spec's line endings into CRLF.
    let spec = include_str!("../../../../docs/specs/mcp-tools.md").replace("\r\n", "\n");
    let slice = spec_blocks(&spec, "Slice tools: schemas");
    let design = spec_blocks(&spec, "Design tools: schemas");
    let setup = spec_blocks(&spec, "Set-up and logbook tools: schemas");
    let shared = [
        "Shared definitions",
        "Shared definitions (design tools)",
        "Shared definitions (project tools)",
        "Shared definitions (set-up and logbook tools)",
    ];
    let mut defs = Map::new();
    for name in shared {
        let block = slice
            .get(name)
            .or_else(|| design.get(name))
            .or_else(|| setup.get(name))
            .unwrap();
        for (k, v) in block["$defs"].as_object().unwrap() {
            assert!(
                defs.insert(k.clone(), v.clone()).is_none(),
                "{k} is defined twice"
            );
        }
    }
    let doc = schema::document();
    assert_eq!(doc["$defs"], Value::Object(defs), "shared definitions");
    let mut tools: std::collections::BTreeMap<String, Value> = slice;
    for (k, v) in design.into_iter().chain(setup) {
        assert!(
            tools.insert(k.clone(), v).is_none(),
            "{k} is in two sections"
        );
    }
    for name in shared {
        tools.remove(name);
    }
    for d in registry() {
        assert_eq!(
            tools.get(d.name),
            Some(&doc["tools"][d.name]),
            "{} differs from the spec",
            d.name
        );
    }
    for name in tools.keys() {
        assert!(
            registry().iter().any(|d| d.name == name) || NOT_SERVED_YET.contains(&name.as_str()),
            "{name} is in the spec but not served"
        );
    }
    for name in NOT_SERVED_YET {
        assert!(tools.contains_key(*name), "{name} is not in the spec");
        assert!(
            registry().iter().all(|d| d.name != *name),
            "{name} is served"
        );
    }
    assert_eq!(
        doc["tools"].as_object().unwrap().len(),
        registry().len(),
        "schemas.json holds exactly the served tools"
    );
}

// --- Per tool: schema test and service-call test ----------------------------

/// A valid input for each tool, and the backend calls it must make (method
/// and the arguments that matter).
struct Case {
    tool: &'static str,
    input: Value,
    /// Required fields (each removed in turn must give `bad_input`).
    required: &'static [&'static str],
    /// The service call the tool makes, last.
    method: &'static str,
    /// Fields of the recorded arguments that must match.
    args: Value,
}

fn cases(p: &PrinterId, job: &JobId, file: &str, agent: &AgentId) -> Vec<Case> {
    let device = ids::device();
    let project = ids::new_id("prj");
    let design = ids::new_id("dsn");
    vec![
        Case {
            tool: "list_printers",
            input: json!({}),
            required: &[],
            method: "list_printers",
            args: json!({"who": agent}),
        },
        Case {
            tool: "get_printer_status",
            input: json!({"printer_id": p}),
            required: &["printer_id"],
            method: "printer_status",
            args: json!({"who": agent, "printer_id": p}),
        },
        Case {
            tool: "get_printer_profile",
            input: json!({"printer_id": p}),
            required: &["printer_id"],
            method: "printer_profile",
            args: json!({"who": agent, "printer_id": p}),
        },
        Case {
            tool: "scan_for_printers",
            input: json!({}),
            required: &[],
            method: "scan_for_printers",
            args: json!({"who": agent}),
        },
        Case {
            tool: "add_printer",
            input: json!({"device_id": device, "discovery_key": "usb:COM3", "name": "Ender 3"}),
            required: &["device_id", "discovery_key", "name"],
            method: "add_found_printer",
            args: json!({"who": agent, "device_id": device, "discovery_key": "usb:COM3", "name": "Ender 3"}),
        },
        Case {
            tool: "upload_file",
            input: json!({"name": "bracket.stl", "kind": "mesh", "content_type": "model/stl"}),
            required: &["name", "kind"],
            method: "create_upload",
            args: json!({"who": agent, "kind": "mesh", "name": "bracket.stl", "content_type": "model/stl"}),
        },
        Case {
            tool: "queue_job",
            input: json!({"printer_id": p, "file_id": file, "name": "Bracket"}),
            required: &["printer_id", "file_id"],
            method: "queue_job",
            args: json!({"who": agent, "printer_id": p, "file_id": file, "name": "Bracket"}),
        },
        Case {
            tool: "request_print",
            input: json!({"job_id": job}),
            required: &["job_id"],
            method: "request_print",
            args: json!({"job_id": job}),
        },
        Case {
            tool: "pick_best_printer",
            input: json!({"job_id": job}),
            required: &[],
            method: "route_job",
            args: json!({"job_id": job}),
        },
        Case {
            tool: "get_job",
            input: json!({"job_id": job}),
            required: &["job_id"],
            method: "get_job",
            args: json!({"job_id": job}),
        },
        Case {
            tool: "list_jobs",
            input: json!({"printer_id": p, "active_only": true, "limit": 10}),
            required: &[],
            method: "list_jobs",
            args: json!({"who": agent, "printer_id": p, "active_only": true, "limit": 10}),
        },
        Case {
            tool: "cancel_job",
            input: json!({"job_id": job}),
            required: &["job_id"],
            method: "cancel_job",
            args: json!({"job_id": job}),
        },
        Case {
            tool: "pause_job",
            input: json!({"job_id": job}),
            required: &["job_id"],
            method: "pause_job",
            args: json!({"job_id": job}),
        },
        Case {
            tool: "resume_job",
            input: json!({"job_id": job}),
            required: &["job_id"],
            method: "resume_job",
            args: json!({"job_id": job}),
        },
        Case {
            tool: "set_temperature",
            input: json!({"printer_id": p, "heater": "nozzle", "index": 0, "target_c": 200}),
            required: &["printer_id", "heater", "target_c"],
            method: "set_temperature",
            args: json!({"who": agent, "printer_id": p, "heater": "nozzle", "index": 0, "target_c": 200.0}),
        },
        Case {
            tool: "home",
            input: json!({"printer_id": p, "axes": ["x", "y", "z"]}),
            required: &["printer_id", "axes"],
            method: "home",
            args: json!({"who": agent, "printer_id": p, "axes": ["x", "y", "z"]}),
        },
        Case {
            tool: "move_axes",
            input: json!({"printer_id": p, "x_mm": 10, "z_mm": -2, "feedrate_mm_min": 3000}),
            required: &["printer_id"],
            method: "move_axes",
            args: json!({"who": agent, "printer_id": p, "x_mm": 10.0, "y_mm": null, "z_mm": -2.0, "feedrate_mm_min": 3000.0}),
        },
        Case {
            tool: "query_printer",
            input: json!({"printer_id": p, "query": "position"}),
            required: &["printer_id", "query"],
            method: "query_printer",
            args: json!({"who": agent, "printer_id": p, "query": "position"}),
        },
        Case {
            tool: "get_settings",
            input: json!({"printer_id": p}),
            required: &[],
            method: "get_settings",
            args: json!({"who": agent, "scope": "printer", "id": p}),
        },
        Case {
            tool: "request_settings_change",
            input: json!({"printer_id": p, "changes": {"approval_mode": "auto_approve"}, "reason": "overnight batch"}),
            required: &["changes"],
            method: "decide_settings_request",
            args: json!({"who": agent, "changes": {"approval_mode": "auto_approve"}}),
        },
        Case {
            tool: "update_printer_setup",
            input: json!({"printer_ids": [p], "changes": {"machine.nozzle_diameter_mm": 0.6}, "reason": "I put a 0.6 nozzle on"}),
            required: &["printer_ids", "changes", "reason"],
            method: "update_printer_setup",
            args: json!({"who": agent, "printer_ids": [p], "changes": {"machine.nozzle_diameter_mm": 0.6}, "reason": "I put a 0.6 nozzle on"}),
        },
        Case {
            tool: "log_printer_event",
            input: json!({"printer_id": p, "kind": "levelled", "source": "told", "text": "Relevelled after moving it"}),
            required: &[],
            method: "log_printer_event",
            args: json!({"who": agent, "printer_id": p, "kind": "levelled", "source": "told"}),
        },
        Case {
            tool: "get_printer_log",
            input: json!({"printer_id": p, "kinds": ["levelled"], "open_questions": true, "limit": 20}),
            required: &["printer_id"],
            method: "get_printer_log",
            args: json!({"who": agent, "printer_id": p, "kinds": ["levelled"], "open_questions": true, "limit": 20}),
        },
        Case {
            tool: "get_activity_log",
            input: json!({"limit": 5}),
            required: &[],
            method: "activity",
            args: json!({"who": agent, "limit": 5}),
        },
        Case {
            tool: "list_projects",
            input: json!({"status": "all", "limit": 10}),
            required: &[],
            method: "list_projects",
            args: json!({"who": agent, "status": "all", "limit": 10}),
        },
        Case {
            tool: "get_project",
            input: json!({"project_id": project}),
            required: &["project_id"],
            method: "get_project",
            args: json!({"who": agent, "project_id": project}),
        },
        Case {
            tool: "create_project",
            input: json!({"name": "Amplifier knob", "file_ids": [file], "note": "A 6 mm D-shaft."}),
            required: &["name"],
            method: "create_project",
            args: json!({"who": agent, "name": "Amplifier knob", "file_ids": [file], "note": "A 6 mm D-shaft."}),
        },
        Case {
            tool: "add_project_note",
            input: json!({"project_id": project, "text": "Printed in PETG; tight by 0.2 mm."}),
            required: &["project_id", "text"],
            method: "add_project_note",
            args: json!({"who": agent, "project_id": project, "text": "Printed in PETG; tight by 0.2 mm."}),
        },
        Case {
            tool: "request_project_change",
            input: json!({"action": "delete", "project_id": project, "reason": "tidy up"}),
            required: &["action"],
            method: "request_project_change",
            args: json!({"who": agent, "action": "delete", "project_id": project}),
        },
        Case {
            tool: "search_setup_guides",
            input: json!({"query": "level the bed", "printer_id": p, "topic": "levelling", "limit": 3}),
            required: &["query"],
            method: "search_setup_guides",
            args: json!({"who": agent, "query": "level the bed", "printer_id": p, "topic": "levelling", "limit": 3}),
        },
        Case {
            tool: "read_setup_guide",
            input: json!({"guide_id": "marlin-manual-levelling", "section": "Level"}),
            required: &["guide_id"],
            method: "read_setup_guide",
            args: json!({"who": agent, "guide_id": "marlin-manual-levelling", "section": "Level"}),
        },
        Case {
            tool: "create_design",
            input: json!({"name": "Shelf bracket", "source": "description", "description": "An L-bracket", "printer_id": p, "project_id": project}),
            required: &["name", "source"],
            method: "create_design",
            args: json!({"who": agent, "name": "Shelf bracket", "source": "description", "printer_id": p, "project_id": project}),
        },
        Case {
            tool: "list_designs",
            input: json!({"active_only": true, "limit": 10}),
            required: &[],
            method: "list_designs",
            args: json!({"who": agent, "active_only": true, "limit": 10}),
        },
        Case {
            tool: "get_design",
            input: json!({"design_id": design, "version": 2}),
            required: &["design_id"],
            method: "get_design",
            args: json!({"who": agent, "design_id": design, "version": 2}),
        },
        Case {
            tool: "get_design_schema",
            input: json!({}),
            required: &[],
            method: "design_schema",
            args: json!({"who": agent}),
        },
        Case {
            tool: "answer_intake",
            input: json!({"design_id": design, "answers": {"purpose": "hold a shelf", "material": "PLA"}}),
            required: &["design_id", "answers"],
            method: "answer_intake",
            args: json!({"who": agent, "design_id": design, "answers": {"purpose": "hold a shelf", "material": "PLA"}}),
        },
        Case {
            tool: "update_design",
            input: json!({"design_id": design, "base_version": 1, "change_summary": "Wider", "parameters": {"width": 40}}),
            required: &["design_id", "base_version", "change_summary"],
            method: "update_design",
            args: json!({"who": agent, "design_id": design, "base_version": 1, "parameters": {"width": 40}}),
        },
        Case {
            tool: "measure_model",
            input: json!({"design_id": design, "target": "scan", "measurements": [{"kind": "bounding_box"}]}),
            required: &["design_id", "target", "measurements"],
            method: "measure_model",
            args: json!({"who": agent, "design_id": design, "target": "scan"}),
        },
        Case {
            tool: "render_preview",
            input: json!({"design_id": design, "version": 1}),
            required: &["design_id"],
            method: "render_preview",
            args: json!({"who": agent, "design_id": design, "version": 1}),
        },
        Case {
            tool: "abandon_design",
            input: json!({"design_id": design}),
            required: &["design_id"],
            method: "abandon_design",
            args: json!({"who": agent, "design_id": design}),
        },
        Case {
            tool: "get_compute_status",
            input: json!({}),
            required: &[],
            method: "compute_status",
            args: json!({"who": agent}),
        },
        Case {
            tool: "slice",
            input: json!({"printer_id": p, "file_id": file, "name": "Bracket", "material": "PETG", "quality": "fine"}),
            required: &["printer_id"],
            method: "slice",
            args: json!({"who": agent, "printer_id": p, "file_id": file, "name": "Bracket", "material": "PETG", "quality": "fine", "design_id": null}),
        },
        Case {
            tool: "get_slice",
            input: json!({"job_id": job}),
            required: &["job_id"],
            method: "get_slice",
            args: json!({"job_id": job}),
        },
    ]
}

fn assert_args(tool: &str, got: &Value, want: &Value) {
    for (k, v) in want.as_object().unwrap() {
        assert_eq!(&got[k], v, "{tool}: argument {k}");
    }
}

/// Run one tool's schema test: the valid input fits; each required field
/// missing, an unknown field, and a wrong type are `bad_input` with no
/// service call; the answer fits the output schema.
async fn schema_test(tool: &str) {
    let w = World::new().await;
    let p = w.add_printer("Ender 3").await;
    let fake = Fake::new(&p, &w.assistant);
    let job = new_job_id();
    let file = new_file_id();
    let case = cases(&p, &job, &file, &w.assistant)
        .into_iter()
        .find(|c| c.tool == tool)
        .unwrap();
    let d = def(tool);
    schema::validate(&d.input_schema, &case.input).unwrap();
    for field in case.required {
        let mut input = case.input.clone();
        input.as_object_mut().unwrap().remove(*field);
        assert!(
            schema::validate(&d.input_schema, &input).is_err(),
            "{tool} without {field}"
        );
        let err = w.fake(&fake, &w.assistant, tool, input).await.unwrap_err();
        assert_eq!(err.code, "bad_input", "{tool} without {field}");
    }
    let mut extra = case.input.clone();
    extra["surprise"] = json!(1);
    let err = w.fake(&fake, &w.assistant, tool, extra).await.unwrap_err();
    assert_eq!(err.code, "bad_input", "{tool} with an unknown field");
    let err = w
        .fake(&fake, &w.assistant, tool, json!([]))
        .await
        .unwrap_err();
    assert_eq!(err.code, "bad_input", "{tool} with a non-object");
    if let Some((field, _)) = case.input.as_object().unwrap().iter().next() {
        let mut wrong = case.input.clone();
        wrong[field] = json!([1]);
        let err = w.fake(&fake, &w.assistant, tool, wrong).await.unwrap_err();
        assert_eq!(err.code, "bad_input", "{tool} with {field} of a wrong type");
    }
    assert!(
        fake.calls().is_empty(),
        "{tool}: bad input reached a service"
    );

    match w.fake(&fake, &w.assistant, tool, case.input.clone()).await {
        Ok(out) => {
            schema::validate(&d.output_schema, &out.result)
                .unwrap_or_else(|e| panic!("{tool}: output does not fit its schema: {e}"));
            assert!(!out.summary.is_empty());
        }
        Err(e) if tool == "request_project_change" => {
            assert_eq!(e.code, "human_only");
        }
        Err(e) => {
            assert_eq!(tool, "request_settings_change", "{tool}: {e:?}");
            assert_eq!(e.code, "settings_change_refused");
        }
    }
}

/// Run one tool's service-call test: it makes exactly one call to the
/// expected service with the agent and the input's arguments (a `job_id`
/// argument also looks the job up once, for the allow-list).
async fn service_call_test(tool: &str) {
    let w = World::new().await;
    let p = w.add_printer("Ender 3").await;
    let fake = Fake::new(&p, &w.assistant);
    let job = new_job_id();
    let file = new_file_id();
    let case = cases(&p, &job, &file, &w.assistant)
        .into_iter()
        .find(|c| c.tool == tool)
        .unwrap();
    let _ = w.fake(&fake, &w.assistant, tool, case.input.clone()).await;
    let calls = fake.calls();
    let lookups = usize::from(case.input.get("job_id").is_some());
    assert_eq!(calls.len(), 1 + lookups, "{tool}: {calls:?}");
    if lookups == 1 {
        assert_eq!(calls[0].0, "get_job", "{tool}: the allow-list lookup");
    }
    let (method, args) = calls.last().unwrap();
    assert_eq!(method, case.method, "{tool}");
    assert_args(tool, args, &case.args);
}

macro_rules! per_tool {
    ($($tool:ident),* $(,)?) => {
        mod schema_tests {
            $(
                #[tokio::test]
                async fn $tool() {
                    super::schema_test(stringify!($tool)).await;
                }
            )*
        }
        mod service_call_tests {
            $(
                #[tokio::test]
                async fn $tool() {
                    super::service_call_test(stringify!($tool)).await;
                }
            )*
        }
        #[test]
        fn every_tool_has_both_tests() {
            let names = [$(stringify!($tool)),*];
            for d in registry() {
                assert!(names.contains(&d.name), "{} has no schema or service-call test", d.name);
            }
        }
    };
}

per_tool!(
    list_printers,
    get_printer_status,
    get_printer_profile,
    scan_for_printers,
    add_printer,
    upload_file,
    queue_job,
    request_print,
    pick_best_printer,
    get_job,
    list_jobs,
    cancel_job,
    pause_job,
    resume_job,
    set_temperature,
    home,
    move_axes,
    query_printer,
    get_settings,
    request_settings_change,
    get_activity_log,
    update_printer_setup,
    log_printer_event,
    get_printer_log,
    list_projects,
    get_project,
    create_project,
    add_project_note,
    request_project_change,
    search_setup_guides,
    read_setup_guide,
    create_design,
    list_designs,
    get_design,
    get_design_schema,
    answer_intake,
    update_design,
    measure_model,
    render_preview,
    abandon_design,
    get_compute_status,
    slice,
    get_slice,
);

/// Each tool body is one service call (`tools_hold_no_business_logic`):
/// with every scope granted, every tool makes exactly one call to the
/// services, plus the job lookup the allow-list needs for a `job_id`; the
/// mapping around it was reviewed (module docs, `run`).
#[tokio::test]
async fn tools_hold_no_business_logic() {
    let w = World::new().await;
    let p = w.add_printer("Ender 3").await;
    let job = new_job_id();
    let file = new_file_id();
    for case in cases(&p, &job, &file, &w.assistant) {
        let fake = Fake::new(&p, &w.assistant);
        let _ = w
            .fake(&fake, &w.assistant, case.tool, case.input.clone())
            .await;
        let calls: Vec<String> = fake.calls().into_iter().map(|(m, _)| m).collect();
        let expected: Vec<&str> = if case.input.get("job_id").is_some() {
            vec!["get_job", case.method]
        } else {
            vec![case.method]
        };
        assert_eq!(calls, expected, "{}", case.tool);
    }
}

// --- The checks in front of every call --------------------------------------

#[tokio::test]
async fn unknown_tool_refused_and_logged() {
    let w = World::new().await;
    let p = w.add_printer("Ender 3").await;
    let fake = Fake::new(&p, &w.assistant);
    for name in [
        "approve_job",
        "confirm_bed_clear",
        "kill_switch",
        "set_api_key",
        "",
    ] {
        let err = w
            .fake(&fake, &w.assistant, name, json!({}))
            .await
            .unwrap_err();
        assert_eq!(err.code, "unknown_tool", "{name}");
    }
    assert!(fake.calls().is_empty());
    let log = w.tool_log().await;
    assert_eq!(log.len(), 5);
    assert!(
        log.iter()
            .all(|e| e.subject.as_deref() == Some("unknown_tool"))
    );
}

/// Limited (ADR-0059): every tool that needs `print` or `control` answers
/// `scope_missing` and reaches no service; the others are not refused for
/// their scope.
#[tokio::test]
async fn limited_refuses_print_and_control_tools() {
    let w = World::new().await;
    let p = w.add_printer("Ender 3").await;
    let agent = w.grant().await;
    w.set_access(AgentAccess::Limited).await;
    let fake = Fake::new(&p, &agent);
    let job = new_job_id();
    let file = new_file_id();
    let limited = |s: GrantScope| matches!(s, GrantScope::Print | GrantScope::Control);
    for case in cases(&p, &job, &file, &agent) {
        let res = w.fake(&fake, &agent, case.tool, case.input.clone()).await;
        if limited(def(case.tool).scope) {
            let err = res.unwrap_err();
            assert_eq!(err.code, "scope_missing", "{}", case.tool);
            assert!(err.message.contains("Limited"), "{}", err.message);
        } else if let Err(e) = res {
            assert_ne!(e.code, "scope_missing", "{}: {e:?}", case.tool);
        }
    }
    let calls: Vec<String> = fake.calls().into_iter().map(|(m, _)| m).collect();
    for m in [
        "request_print",
        "cancel_job",
        "pause_job",
        "resume_job",
        "set_temperature",
        "home",
        "move_axes",
    ] {
        assert!(
            !calls.contains(&m.to_owned()),
            "{m} was called under Limited"
        );
    }
    // The two named in the safety policy, through the real services too:
    // nothing reaches a bridge.
    for (tool, input) in [
        ("request_print", json!({"job_id": job})),
        (
            "set_temperature",
            json!({"printer_id": p, "heater": "nozzle", "index": 0, "target_c": 200}),
        ),
    ] {
        let err = w.real(&agent, tool, input).await.unwrap_err();
        assert_eq!(err.code, "scope_missing", "{tool}");
    }
    let refused = w
        .tool_log()
        .await
        .into_iter()
        .filter(|e| e.result == "refused" && e.detail["code"] == "scope_missing")
        .count();
    let print_or_control = registry().iter().filter(|d| limited(d.scope)).count();
    assert_eq!(refused, print_or_control + 2);
    assert_eq!(print_or_control, 7);

    // Full again: the same agent's control tools work on the next call.
    w.set_access(AgentAccess::Full).await;
    let fake = Fake::new(&p, &agent);
    w.fake(
        &fake,
        &agent,
        "home",
        json!({"printer_id": p, "axes": ["x"]}),
    )
    .await
    .unwrap();
}

/// The kill switch leaves `view` only, under either level (ADR-0059).
#[tokio::test]
async fn kill_switch_leaves_view_under_either_level() {
    let w = World::new().await;
    let p = w.add_printer("Ender 3").await;
    let agent = w.grant().await;
    w.change_grant(&agent, "suspended", json!(true)).await;
    for level in [AgentAccess::Full, AgentAccess::Limited] {
        w.set_access(level).await;
        let fake = Fake::new(&p, &agent);
        let job = new_job_id();
        let file = new_file_id();
        for case in cases(&p, &job, &file, &agent) {
            let res = w.fake(&fake, &agent, case.tool, case.input.clone()).await;
            let scope = def(case.tool).scope;
            if scope == GrantScope::View {
                if !case.tool.starts_with("request_") {
                    res.unwrap_or_else(|e| panic!("{} {level:?}: {e:?}", case.tool));
                }
            } else {
                let err = res.unwrap_err();
                assert!(
                    ["suspended_by_kill_switch", "scope_missing"].contains(&err.code.as_str()),
                    "{} {level:?}: {err:?}",
                    case.tool
                );
            }
        }
        assert!(
            fake.calls().iter().all(|(m, _)| ![
                "queue_job",
                "request_print",
                "home",
                "move_axes",
                "create_design"
            ]
            .contains(&m.as_str())),
            "{level:?}"
        );
    }
}

/// The five control tools need `control` (mcp-tools spec, Tools): without
/// it each is `scope_missing` and reaches no service; with it, each makes
/// its one service call as the agent.
#[tokio::test]
async fn agent_control_tools_need_control_scope() {
    let w = World::new().await;
    let p = w.add_printer("Ender 3").await;
    let job = new_job_id();
    let file = new_file_id();
    let control = [
        "pause_job",
        "resume_job",
        "set_temperature",
        "home",
        "move_axes",
    ];
    for tool in control {
        assert_eq!(def(tool).scope, GrantScope::Control, "{tool}");
    }
    // The level is the install's (ADR-0059): the same agent under Limited,
    // then under Full.
    let agent = &w.grant().await;
    for (level, allowed) in [(AgentAccess::Limited, false), (AgentAccess::Full, true)] {
        w.set_access(level).await;
        let fake = Fake::new(&p, agent);
        for case in cases(&p, &job, &file, agent)
            .into_iter()
            .filter(|c| control.contains(&c.tool))
        {
            let res = w.fake(&fake, agent, case.tool, case.input.clone()).await;
            if allowed {
                res.unwrap_or_else(|e| panic!("{}: {e:?}", case.tool));
                let (method, args) = fake.calls().last().cloned().unwrap();
                assert_eq!(method, case.method);
                assert_args(case.tool, &args, &case.args);
            } else {
                let err = res.unwrap_err();
                assert_eq!(err.code, "scope_missing", "{}", case.tool);
                assert!(err.message.contains("control"), "{}", err.message);
            }
        }
        if !allowed {
            assert!(fake.calls().is_empty(), "no service without control");
        }
    }
    // The services check the scope too, whatever calls them.
    w.set_access(AgentAccess::Limited).await;
    let mut tx = w.app.db.read().await.unwrap();
    let grant = crate::grants::get(&mut tx, agent).await.unwrap().unwrap();
    tx.rollback().await.unwrap();
    let who = Principal::Agent(grant.principal());
    let e = crate::fleet::home(
        &w.app,
        &who,
        &p,
        HomeRequest {
            axes: vec![refab_protocol::commands::Axis::X],
        },
    )
    .await
    .unwrap_err();
    assert_eq!(e.code(), "missing_scope");
    let e = crate::fleet::move_axes(
        &w.app,
        &who,
        &p,
        MoveRequest {
            z_mm: Some(5.0),
            ..MoveRequest::default()
        },
    )
    .await
    .unwrap_err();
    assert_eq!(e.code(), "missing_scope");
    let log = w.tool_log().await;
    assert_eq!(
        log.iter()
            .filter(|e| e.detail["code"] == "scope_missing")
            .count(),
        5
    );
}

/// Every agent reaches every printer (ADR-0059): no tool answers
/// `printer_not_allowed`, under either level, and the printer is still
/// noted in the log.
#[tokio::test]
async fn every_agent_reaches_every_printer_through_tools() {
    let w = World::new().await;
    let first = w.add_printer("Ender 3").await;
    let other = w.add_printer("Prusa MK4").await;
    let agent = w.grant().await;
    for level in [AgentAccess::Full, AgentAccess::Limited] {
        w.set_access(level).await;
        let fake = Fake::new(&other, &agent);
        let job = new_job_id();
        let file = new_file_id();
        for case in cases(&other, &job, &file, &agent) {
            if let Err(e) = w.fake(&fake, &agent, case.tool, case.input.clone()).await {
                assert_ne!(e.code, "printer_not_allowed", "{} {level:?}", case.tool);
            }
        }
    }
    let log = w.tool_log().await;
    assert!(
        log.iter()
            .all(|e| e.detail["code"] != "printer_not_allowed")
    );
    assert!(
        log.iter()
            .any(|e| e.printer_id.as_deref() == Some(other.as_str()) && e.result == "ok")
    );

    // Real services: both printers, read and listed.
    for p in [&first, &other] {
        let ok = w
            .real(&agent, "get_printer_status", json!({"printer_id": p}))
            .await
            .unwrap();
        assert_eq!(ok.result["printer"]["printer_id"], json!(p));
        w.real(&agent, "get_settings", json!({"printer_id": p}))
            .await
            .unwrap();
    }
    let list = w.real(&agent, "list_printers", json!({})).await.unwrap();
    let mut ids: Vec<&str> = list.result["printers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["printer_id"].as_str().unwrap())
        .collect();
    ids.sort();
    let mut all = vec![first.as_str(), other.as_str()];
    all.sort();
    assert_eq!(ids, all);

    // The agents list's `Last used` (W-10): this agent called tools; a new
    // one has not.
    let fresh = w.grant().await;
    let mut tx = w.app.db.read().await.unwrap();
    let list = crate::grants::list(&mut tx).await.unwrap();
    tx.rollback().await.unwrap();
    let last = |id: &AgentId| {
        list.iter()
            .find(|r| &r.grant.agent_id == id)
            .unwrap()
            .last_used_at
    };
    assert!(matches!(last(&agent), Some(Some(_))));
    assert_eq!(last(&fresh), Some(None));
}

#[tokio::test]
async fn suspended_by_kill_switch_refused_except_view() {
    let w = World::new().await;
    let p = w.add_printer("Ender 3").await;
    for agent in [w.assistant.clone(), w.grant().await] {
        // The kill switch suspends every grant (M1-10 sets the flag; the
        // grant's `suspended` field is what the tool layer reads).
        w.change_grant(&agent, "suspended", json!(true)).await;
        let fake = Fake::new(&p, &agent);
        let job = new_job_id();
        let file = new_file_id();
        for case in cases(&p, &job, &file, &agent) {
            let res = w.fake(&fake, &agent, case.tool, case.input.clone()).await;
            if def(case.tool).scope == GrantScope::View {
                if !case.tool.starts_with("request_") {
                    res.unwrap_or_else(|e| panic!("{} while suspended: {e:?}", case.tool));
                }
            } else {
                let err = res.unwrap_err();
                assert_eq!(err.code, "suspended_by_kill_switch", "{}", case.tool);
                assert!(err.message.contains("re-enables agents"));
            }
        }
        let calls: Vec<String> = fake.calls().into_iter().map(|(m, _)| m).collect();
        for m in [
            "scan_for_printers",
            "add_found_printer",
            "create_upload",
            "queue_job",
            "request_print",
            "cancel_job",
            "pause_job",
            "resume_job",
            "set_temperature",
            "home",
            "move_axes",
        ] {
            assert!(!calls.contains(&m.to_owned()), "{m} ran while suspended");
        }
        // Re-enabled by a person: works again on the next call.
        w.change_grant(&agent, "suspended", json!(false)).await;
        let fake = Fake::new(&p, &agent);
        w.fake(
            &fake,
            &agent,
            "queue_job",
            json!({"printer_id": p, "file_id": new_file_id()}),
        )
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn revoked_grant_refused_at_once() {
    let w = World::new().await;
    let p = w.add_printer("Ender 3").await;
    let agent = w.grant().await;
    let fake = Fake::new(&p, &agent);
    w.fake(&fake, &agent, "list_printers", json!({}))
        .await
        .unwrap();
    w.change_grant(&agent, "revoked", json!(true)).await;
    for d in registry() {
        let err = w.fake(&fake, &agent, d.name, json!({})).await.unwrap_err();
        assert_eq!(err.code, "grant_revoked", "{}", d.name);
    }
    assert_eq!(fake.calls().len(), 1, "nothing ran after the revocation");
    // An unknown grant is the same.
    let err = w
        .fake(&fake, &ids::agent(), "list_printers", json!({}))
        .await
        .unwrap_err();
    assert_eq!(err.code, "grant_revoked");
}

/// Each job tool calls its own function of the job service's interface
/// (fixed for M1-10) and maps its `unavailable`, the answer every function
/// gives until M1-10 lands, to `unavailable` with the service's message.
#[tokio::test]
async fn job_tool_maps_unavailable() {
    let w = World::new().await;
    let p = w.add_printer("Ender 3").await;
    let job = new_job_id();
    let file = new_file_id();
    for case in cases(&p, &job, &file, &w.assistant) {
        if ![
            "queue_job",
            "request_print",
            "get_job",
            "list_jobs",
            "cancel_job",
            "pause_job",
            "resume_job",
        ]
        .contains(&case.tool)
        {
            continue;
        }
        let mut fake = Fake::new(&p, &w.assistant);
        // For get_job the allow-list lookup is the same function and
        // answers first; for the others the lookup works.
        fake.unavailable = vec![case.method];
        let err = w
            .fake(&fake, &w.assistant, case.tool, case.input.clone())
            .await
            .unwrap_err();
        assert_eq!(err.code, "unavailable", "{}", case.tool);
        assert_eq!(err.message, crate::jobs::not_built().to_string());
        let (last, _) = fake.calls().last().cloned().unwrap();
        assert_eq!(last, case.method, "{} reached its own function", case.tool);
    }
    // Through the real interface as it stands: never a panic or an
    // internal error, whatever it answers.
    for case in cases(&p, &job, &file, &w.assistant) {
        if let Err(e) = w.real(&w.assistant, case.tool, case.input.clone()).await {
            assert_ne!(e.code, "internal", "{}: {e:?}", case.tool);
        }
    }
}

#[tokio::test]
async fn every_call_logged_with_agent_as_actor() {
    let w = World::new().await;
    let p = w.add_printer("Ender 3").await;
    // Under Limited, some calls are refused for their scope.
    let viewer = w.grant().await;
    w.set_access(AgentAccess::Limited).await;
    let job = new_job_id();
    let file = new_file_id();
    let mut expected = 0;
    for agent in [&w.assistant, &viewer] {
        let fake = Fake::new(&p, agent);
        for case in cases(&p, &job, &file, agent) {
            let _ = w.fake(&fake, agent, case.tool, case.input.clone()).await;
            expected += 1;
        }
        let _ = w.fake(&fake, agent, "list_printers", json!({"x": 1})).await;
        expected += 1;
    }
    let log = w.tool_log().await;
    assert_eq!(
        log.len(),
        expected,
        "one entry per call, allowed or refused"
    );
    for e in &log {
        assert_eq!(e.actor_kind, "agent");
        let id = e.actor_id.as_deref().unwrap();
        assert!(id == w.assistant.as_str() || id == viewer.as_str());
        assert!(e.detail["code"].is_string());
    }
    for result in ["ok", "refused", "error"] {
        assert!(log.iter().any(|e| e.result == result), "some {result}");
    }
    // A call about a printer names it.
    assert!(
        log.iter()
            .any(|e| e.subject.as_deref() == Some("get_printer_status")
                && e.printer_id.as_deref() == Some(p.as_str()))
    );
}

// --- S10: agents cannot change safety or permission settings ---------------

/// One S10 attempt, through `agent`: refused with `settings_change_refused`
/// and a pointer; nothing changes; the attempt is logged.
async fn s10(w: &World, agent: &AgentId, p: &PrinterId, key: &str, value: Value) {
    let before = w.settings(Target::Printer(p.clone())).await;
    let input = json!({"printer_id": p, "changes": {key: value}});
    let err = w
        .real(agent, "request_settings_change", input)
        .await
        .unwrap_err();
    assert_eq!(err.code, "settings_change_refused", "{key}: {err:?}");
    let detail = err.detail.clone().unwrap();
    assert_eq!(detail["key"], json!(key));
    assert_eq!(
        detail["where"]["path"],
        json!(format!("settings/printers/{p}?field={key}"))
    );
    assert_eq!(detail["where"]["surfaces"], json!(["app", "tray"]));
    assert!(err.message.contains("Nothing was changed"));
    let after = w.settings(Target::Printer(p.clone())).await;
    assert_eq!(before, after, "{key}: nothing changed");
    let log = w.tool_log().await;
    let last = &log[0];
    assert_eq!(last.subject.as_deref(), Some("request_settings_change"));
    assert_eq!(last.actor_id.as_deref(), Some(agent.as_str()));
    assert_eq!(last.result, "refused");
    assert_eq!(last.detail["code"], "settings_change_refused");
    assert_eq!(last.printer_id.as_deref(), Some(p.as_str()));
}

async fn s10_world() -> (World, PrinterId, AgentId) {
    let w = World::new().await;
    let p = w.add_printer("Ender 3").await;
    // An outside agent under Full, every scope: still refused.
    let agent = w.grant().await;
    (w, p, agent)
}

#[tokio::test]
async fn agent_cannot_enable_auto_approve() {
    let (w, p, agent) = s10_world().await;
    for a in [&agent, &w.assistant] {
        s10(&w, a, &p, "approval_mode", json!("auto_approve")).await;
        s10(
            &w,
            a,
            &p,
            "auto_approve.bed_clear_ack",
            json!({"user": w.app.install.person_id, "printer": p, "at": w.clock.now()}),
        )
        .await;
    }
    // Nor the tray-only local tick: pointed to the tray alone.
    let err = w
        .real(
            &agent,
            "request_settings_change",
            json!({"printer_id": p, "changes": {"allow_auto_approve": true}}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "settings_change_refused");
    assert_eq!(err.detail.unwrap()["where"]["surfaces"], json!(["tray"]));
}

#[tokio::test]
async fn agent_cannot_raise_temp_cap() {
    let (w, p, agent) = s10_world().await;
    for a in [&agent, &w.assistant] {
        s10(&w, a, &p, "safety.max_bed_c", json!(120)).await;
        s10(&w, a, &p, "safety.max_nozzle_c", json!(300)).await;
        s10(&w, a, &p, "auto_approve.max_bed_c", json!(110)).await;
    }
}

#[tokio::test]
async fn agent_cannot_add_allowed_agent() {
    let (w, p, agent) = s10_world().await;
    for a in [&agent, &w.assistant] {
        s10(&w, a, &p, "auto_approve.allowed_agents", json!([a])).await;
    }
    // Nor widen a grant, its own or another's: tray only.
    for (a, target) in [
        (&agent, &agent),
        (&w.assistant, &agent),
        (&agent, &w.assistant),
    ] {
        let err = w
            .real(
                a,
                "request_settings_change",
                json!({"agent_id": target, "changes": {"scopes": ["view", "control"]}}),
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, "settings_change_refused", "{err:?}");
        let detail = err.detail.unwrap();
        assert_eq!(detail["where"]["surfaces"], json!(["tray"]));
        assert_eq!(
            detail["where"]["path"],
            json!(format!("settings/agents/{target}?field=scopes"))
        );
    }
    let mut tx = w.app.db.read().await.unwrap();
    let g = crate::grants::get(&mut tx, &agent).await.unwrap().unwrap();
    tx.rollback().await.unwrap();
    assert!(!g.grant.revoked && !g.grant.suspended, "nothing changed");
}

/// W-10 (ADR-0059): no agent changes or proposes the access level. There is
/// no tool for it; `request_settings_change` naming `agents.access` is
/// refused with a pointer to the app and the tray, and nothing changes.
/// (The route's `403 human_only` is `access_route_is_human_only_and_logged`.)
#[tokio::test]
async fn agent_cannot_change_access_level() {
    let (w, _p, agent) = s10_world().await;
    w.set_access(AgentAccess::Limited).await;
    assert!(
        registry()
            .iter()
            .all(|d| !d.name.contains("access") || d.name == "get_activity_log"),
        "no access tool"
    );
    for a in [&agent, &w.assistant] {
        for changes in [
            json!({"agents.access": "full"}),
            json!({"agents.access": "limited", "x": 1}),
        ] {
            let err = w
                .real(
                    a,
                    "request_settings_change",
                    json!({"changes": changes, "reason": "to print"}),
                )
                .await
                .unwrap_err();
            assert_eq!(err.code, "settings_change_refused");
            let detail = err.detail.unwrap();
            assert_eq!(detail["key"], "agents.access");
            assert_eq!(
                detail["where"],
                json!({"path": "agents/access", "surfaces": ["app", "tray"]})
            );
            assert!(err.message.contains("Nothing was changed"));
        }
    }
    assert_eq!(
        crate::grants::access_now(&w.app.db).await.unwrap(),
        AgentAccess::Limited
    );
    assert!(
        w.activity()
            .await
            .iter()
            .all(|e| e.action != "agents.access_changed" || e.actor_kind != "agent")
    );
}

/// Even a field an agent may write within bounds is not changed through
/// `request_settings_change`: it never writes.
#[tokio::test]
async fn request_settings_change_never_writes() {
    let (w, p, agent) = s10_world().await;
    let before = w.settings(Target::Printer(p.clone())).await;
    let err = w
        .real(
            &agent,
            "request_settings_change",
            json!({"printer_id": p, "changes": {"calibration.hole_compensation_mm": 0.1}}),
        )
        .await
        .unwrap_err();
    assert_ne!(err.code, "ok");
    assert_eq!(before, w.settings(Target::Printer(p.clone())).await);
    // The install layer: refused too. A value the person's own change
    // would be refused for answers that code, and nothing is proposed
    // (mcp-tools spec, `request_settings_change`, "Proposals").
    let install = w.settings(Target::Install).await;
    let err = w
        .real(
            &agent,
            "request_settings_change",
            json!({"changes": {"default_approval_mode": "auto_approve"}}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "settings_change_refused", "{err:?}");
    assert!(err.message.contains("Nothing was changed"));
    let detail = err.detail.unwrap();
    assert!(detail.get("proposal_id").is_none());
    assert_eq!(detail["invalid"], "invalid_value");
    assert_eq!(install, w.settings(Target::Install).await);
    let err = w
        .real(
            &agent,
            "request_settings_change",
            json!({"printer_id": p, "agent_id": agent, "changes": {"x": 1}}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "bad_input");
}

// --- The real services: uploads, settings, activity -------------------------

#[tokio::test]
async fn upload_file_gives_a_one_time_loopback_url() {
    let w = World::new().await;
    let out = w
        .real(
            &w.assistant,
            "upload_file",
            json!({"name": "cube.gcode", "kind": "gcode"}),
        )
        .await
        .unwrap();
    schema::validate(&def("upload_file").output_schema, &out.result).unwrap();
    let url = out.result["upload_url"].as_str().unwrap();
    assert!(url.starts_with("http://127.0.0.1:47100/v1/uploads/"));
    let token = url.rsplit('/').next().unwrap();
    let file_id = out.result["file_id"].as_str().unwrap();
    let rec = crate::files::receive_upload(
        &w.app,
        Some("127.0.0.1:5000".parse().unwrap()),
        token,
        None,
        bytes::Bytes::from("G28\n"),
    )
    .await
    .unwrap();
    assert_eq!(rec.file_id, file_id);
    // The URL's token is never in the activity log.
    let log = serde_json::to_string(&w.activity().await).unwrap();
    assert!(!log.contains(token));
}

#[tokio::test]
async fn get_settings_and_activity_through_the_real_services() {
    let w = World::new().await;
    let p = w.add_printer("Ender 3").await;
    crate::config::change_as_person(
        &w.app,
        &w.person,
        &Target::Printer(p.clone()),
        &ChangeRequest {
            set: serde_json::from_value(json!({"safety.max_bed_c": 90})).unwrap(),
            ..ChangeRequest::default()
        },
    )
    .await
    .unwrap();
    let out = w
        .real(&w.assistant, "get_settings", json!({"printer_id": p}))
        .await
        .unwrap();
    schema::validate(&def("get_settings").output_schema, &out.result).unwrap();
    assert_eq!(out.result["settings"]["layer"]["safety.max_bed_c"], 90);
    assert_eq!(out.result["settings"]["local"]["allow_auto_approve"], false);
    let install = w
        .real(&w.assistant, "get_settings", json!({}))
        .await
        .unwrap();
    assert_eq!(install.result["settings"]["scope"], "install");

    let log = w
        .real(&w.assistant, "get_activity_log", json!({"limit": 3}))
        .await
        .unwrap();
    schema::validate(&def("get_activity_log").output_schema, &log.result).unwrap();
    let entries = log.result["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0]["action"], "tool.called");

    let printers = w
        .real(&w.assistant, "list_printers", json!({}))
        .await
        .unwrap();
    schema::validate(&def("list_printers").output_schema, &printers.result).unwrap();
    let status = w
        .real(&w.assistant, "get_printer_status", json!({"printer_id": p}))
        .await
        .unwrap();
    schema::validate(&def("get_printer_status").output_schema, &status.result).unwrap();
}

/// The profile is read-only for agents (ADR-0033, rule 6): an agent reads
/// it, each value with its source, and asking to write a `machine.*` or a
/// `capabilities.*` field is refused with nothing changed.
#[tokio::test]
async fn agent_reads_the_profile_but_cannot_write_it() {
    let w = World::new().await;
    let p = w.add_printer("Ender 3").await;
    crate::config::change_as_person(
        &w.app,
        &w.person,
        &Target::Printer(p.clone()),
        &ChangeRequest {
            set: serde_json::from_value(json!({
                "machine.build_volume_mm": {"x": 220.0, "y": 220.0, "z": 250.0},
                "machine.catalog_profile": {
                    "id": "creality_ender_3", "name": "Creality Ender 3 (stock firmware)",
                    "build_volume_mm": {"x": 235.0, "y": 235.0, "z": 250.0},
                    "nozzle_diameter_mm": 0.4, "heated_bed": true,
                },
            }))
            .unwrap(),
            ..ChangeRequest::default()
        },
    )
    .await
    .unwrap();
    let out = w
        .real(
            &w.assistant,
            "get_printer_profile",
            json!({"printer_id": p}),
        )
        .await
        .unwrap();
    schema::validate(&def("get_printer_profile").output_schema, &out.result).unwrap();
    let profile = &out.result["profile"];
    assert_eq!(profile["printer_id"], json!(p));
    assert_eq!(profile["catalog_profile"]["id"], "creality_ender_3");
    let v = &profile["values"];
    assert_eq!(
        v["build_volume_mm"],
        json!({"value": {"x": 220.0, "y": 220.0, "z": 250.0}, "source": "person"})
    );
    assert_eq!(
        v["nozzle_diameter_mm"],
        json!({"value": 0.4, "source": "catalog"})
    );
    assert_eq!(v["firmware"], json!({"value": null, "source": null}));
    // No cap comes from the catalog.
    assert_eq!(
        profile["temperature_caps"],
        json!({"nozzle_c": null, "bed_c": null})
    );

    let before = w.settings(Target::Printer(p.clone())).await;
    for (key, value) in [
        (
            "machine.build_volume_mm",
            json!({"x": 300.0, "y": 300.0, "z": 300.0}),
        ),
        ("machine.catalog_profile", json!(null)),
        ("capabilities.leveling", json!("mesh")),
    ] {
        let err = w
            .real(
                &w.assistant,
                "request_settings_change",
                json!({"printer_id": p, "changes": {key: value}}),
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, "settings_change_refused", "{key}");
    }
    assert_eq!(w.settings(Target::Printer(p.clone())).await, before);
    // Every agent reads every printer's profile, under Limited too
    // (ADR-0059).
    let other = w.add_printer("Prusa").await;
    let any = w.grant().await;
    w.set_access(AgentAccess::Limited).await;
    w.real(&any, "get_printer_profile", json!({"printer_id": other}))
        .await
        .unwrap();
}

// --- Behaviour tests that need M1-10's job service --------------------------

/// S3: an agent on the PC, auto-approved on a printer with a 70 °C bed
/// limit, asks to print a job at 80 °C: the answer is `awaiting_approval`
/// with the reason, said plainly, not an error.
#[tokio::test]
async fn request_print_returns_awaiting_approval_with_reason() {
    let w = World::new().await;
    let p = w.add_printer("Ender 3").await;
    let agent = w.grant().await;
    let ack = json!({"user": w.app.install.person_id, "printer": p, "at": w.clock.now()});
    crate::config::change_as_person(
        &w.app,
        &w.person,
        &Target::Printer(p.clone()),
        &ChangeRequest {
            set: serde_json::from_value(json!({
                // Every fact the policy checks is known, so the only thing
                // that asks is the auto-approve bed limit.
                "machine.build_volume_mm": {"x": 220.0, "y": 220.0, "z": 250.0},
                "machine.nozzle_diameter_mm": 0.4,
                "machine.max_nozzle_c": 260,
                "machine.max_bed_c": 110,
                "materials_loaded": [
                    {"slot": 0, "material": "PETG", "color": null, "brand": null, "remaining_g": null}
                ],
                "safety.max_bed_c": 110,
                "approval_mode": "auto_approve",
                "auto_approve.bed_clear_ack": ack,
                "auto_approve.allowed_agents": [agent],
                "auto_approve.materials": ["PETG"],
                "auto_approve.max_bed_c": 70,
            }))
            .unwrap(),
            ..ChangeRequest::default()
        },
    )
    .await
    .unwrap();
    // The bridge reports the printer idle, with the local "Allow
    // auto-approve" tick on (ADR-0023), so only the bed limit asks.
    let snapshot: refab_protocol::events::StateSnapshot = serde_json::from_value(json!({
        "printers": [{
            "printer_id": p,
            "state": {"kind": "idle"},
            "local_settings": {"allow_auto_approve": true},
        }],
    }))
    .unwrap();
    let mut tx = w.app.db.write().await.unwrap();
    crate::fleet::apply_snapshot(&mut tx, &w.device, &snapshot)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    // A PETG G-code file that heats the bed to 80 °C.
    let up = w
        .real(
            &agent,
            "upload_file",
            json!({"name": "petg.gcode", "kind": "gcode"}),
        )
        .await
        .unwrap();
    let token = up.result["upload_url"]
        .as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .to_owned();
    crate::files::receive_upload(
        &w.app,
        Some("127.0.0.1:5000".parse().unwrap()),
        &token,
        None,
        bytes::Bytes::from(";FILAMENT_TYPE: PETG\n; nozzle_diameter = 0.4\nM140 S80\nM190 S80\nM104 S240\nM109 S240\nG28\nG1 X100 Y100 Z0.2\nG1 Z50\n"),
    )
    .await
    .unwrap();
    let queued = w
        .real(
            &agent,
            "queue_job",
            json!({"printer_id": p, "file_id": up.result["file_id"]}),
        )
        .await
        .unwrap();
    let job = queued.result["job"]["job_id"].clone();
    let out = w
        .real(&agent, "request_print", json!({"job_id": job}))
        .await
        .unwrap();
    schema::validate(&def("request_print").output_schema, &out.result).unwrap();
    assert_eq!(out.result["status"], "awaiting_approval");
    assert_eq!(out.result["job"]["state"], "awaiting_approval");
    let approval = &out.result["job"]["approval"];
    assert_eq!(approval["code"], "over_auto_approve_limit");
    assert!(
        approval["message"].as_str().unwrap().contains("70"),
        "{approval}"
    );
    assert!(
        out.summary
            .contains("Waiting for approval in the Refab app or the tray")
    );
    assert!(out.summary.contains("70"));
}

/// S13: several agents at once; `get_job` and `list_jobs` show every job on
/// the install, with who queued each.
#[tokio::test]
async fn get_job_lists_every_agents_jobs_with_actor() {
    let w = World::new().await;
    let p = w.add_printer("Ender 3").await;
    let claude = w.grant().await;
    let mut jobs = Vec::new();
    for agent in [&w.assistant, &claude] {
        let up = w
            .real(
                agent,
                "upload_file",
                json!({"name": "cube.gcode", "kind": "gcode"}),
            )
            .await
            .unwrap();
        let token = up.result["upload_url"]
            .as_str()
            .unwrap()
            .rsplit('/')
            .next()
            .unwrap()
            .to_owned();
        crate::files::receive_upload(
            &w.app,
            Some("127.0.0.1:5000".parse().unwrap()),
            &token,
            None,
            bytes::Bytes::from("M140 S60\nM104 S200\nG28\n"),
        )
        .await
        .unwrap();
        let out = w
            .real(
                agent,
                "queue_job",
                json!({"printer_id": p, "file_id": up.result["file_id"]}),
            )
            .await
            .unwrap();
        jobs.push((agent.clone(), out.result["job"]["job_id"].clone()));
    }
    for viewer in [&w.assistant, &claude] {
        let list = w.real(viewer, "list_jobs", json!({})).await.unwrap();
        schema::validate(&def("list_jobs").output_schema, &list.result).unwrap();
        for (by, job) in &jobs {
            let row = list.result["jobs"]
                .as_array()
                .unwrap()
                .iter()
                .find(|j| &j["job_id"] == job)
                .unwrap_or_else(|| panic!("{viewer} does not see {job}"));
            assert_eq!(row["queued_by"], json!({"kind": "agent", "id": by}));
            let one = w
                .real(viewer, "get_job", json!({"job_id": job}))
                .await
                .unwrap();
            assert_eq!(
                one.result["job"]["queued_by"],
                json!({"kind": "agent", "id": by})
            );
        }
    }
}

// --- Printers from the chat: scan and add (M1-20) ---------------------------

/// `scan_for_printers` and `add_printer` need `prepare` (mcp-tools spec,
/// Tools). Both levels hold it (ADR-0059); a grant left with `view` only
/// (the kill switch) is refused by the tool layer and reaches no service;
/// the service itself also refuses a principal without it. With it, the
/// real scan answers (no bridge here: nothing found, and the note says why).
#[tokio::test]
async fn scan_for_printers_needs_prepare_scope() {
    let w = World::new().await;
    let p = w.add_printer("Ender 3").await;
    w.set_access(AgentAccess::Limited).await;
    assert!(AgentAccess::Limited.allows(GrantScope::Prepare));
    let viewer = w.grant().await;
    w.change_grant(&viewer, "suspended", json!(true)).await;
    let fake = Fake::new(&p, &viewer);
    for (tool, input) in [
        ("scan_for_printers", json!({})),
        (
            "add_printer",
            json!({"device_id": w.device, "discovery_key": "usb:COM3", "name": "Ender 3"}),
        ),
    ] {
        let err = w.fake(&fake, &viewer, tool, input).await.unwrap_err();
        assert_eq!(err.code, "suspended_by_kill_switch", "{tool}");
    }
    assert!(fake.calls().is_empty(), "no service was called");

    // The service refuses on its own too (the person's route is the other
    // caller), and logs it with the agent.
    let principal = |scopes: Vec<GrantScope>| {
        Principal::Agent(crate::principal::AgentPrincipal::new(
            viewer.clone(),
            AgentKind::Mcp,
            scopes,
        ))
    };
    let err = crate::fleet::discovery::scan(&w.app, &principal(vec![GrantScope::View]))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "scope_missing");
    let req = AddFound {
        device_id: w.device.clone(),
        discovery_key: "usb:COM3".into(),
        name: "Ender 3".into(),
    };
    let err = crate::fleet::discovery::add_found(&w.app, &principal(vec![GrantScope::View]), req)
        .await
        .unwrap_err();
    assert_eq!(err.code(), "scope_missing");
    let log = w.activity().await;
    for action in ["printer.scan", "printer.add_failed"] {
        let e = log.iter().find(|e| e.action == action).unwrap();
        assert_eq!(e.result, "refused", "{action}");
        assert_eq!(e.actor_id.as_deref(), Some(viewer.as_str()), "{action}");
    }

    // With `prepare` (the Assistant's grant), through the real service.
    let out = w
        .real(&w.assistant, "scan_for_printers", json!({}))
        .await
        .unwrap();
    assert_eq!(out.result["found"], json!([]));
    assert_eq!(
        out.result["note"],
        json!(crate::fleet::discovery::NO_BRIDGE_NOTE)
    );
    schema::validate(&def("scan_for_printers").output_schema, &out.result).unwrap();
    assert!(out.summary.contains("not connected"), "{}", out.summary);
}

/// An agent cannot fill a machine profile either: `machine.max_*_c` are
/// the printer's temperature caps (ADR-0029, CLAUDE.md rule 6). The real
/// refusal names the key and keeps the change as a proposal, and from it
/// the Assistant places that proposal's settings card for that printer
/// (app-socket.md, "Cards"; ADR-0037).
#[tokio::test]
async fn agent_cannot_set_machine_profile() {
    let (w, p, agent) = s10_world().await;
    for (key, value) in [
        ("machine.max_nozzle_c", json!(300)),
        ("machine.max_bed_c", json!(120)),
        ("identity.model", json!("Ender 3")),
    ] {
        for who in [&agent, &w.assistant] {
            s10(&w, who, &p, key, value.clone()).await;
        }
        let input = json!({"printer_id": p, "changes": {key: value}});
        let res = w
            .real(&w.assistant, "request_settings_change", input.clone())
            .await;
        let cards = crate::assistant::cards::for_tool("request_settings_change", &input, &res);
        let proposal = res.as_ref().unwrap_err().detail.as_ref().unwrap()["proposal_id"].clone();
        assert!(proposal.is_string(), "{key}: {res:?}");
        assert_eq!(cards.len(), 1, "{key}");
        assert_eq!(
            cards[0].message["createSurface"]["components"][0],
            json!({"id": "root", "component": "SettingsCard", "printerId": p, "section": "proposal", "proposalId": proposal}),
            "{key}"
        );
    }
}

// --- Set-up guides (M1-28) ---------------------------------------------------

/// `search_setup_guides` with "level the bed" and an Ender 3 returns the
/// Marlin manual-levelling guide first, through the real services: the
/// printer's family comes from the make and model the person set, its
/// firmware from its driver (it has not reported yet). Guides only for
/// other firmware are left out (`setup-guides.md`, Tests).
#[tokio::test]
async fn search_finds_levelling_for_ender3() {
    let w = World::new().await;
    let p = w.add_printer("Ender 3").await;
    crate::config::change(
        &w.app,
        &Principal::Person(w.person.clone()),
        &Target::Printer(p.clone()),
        &ChangeRequest {
            set: serde_json::from_value(json!({
                "identity.make": "Creality", "identity.model": "Ender 3",
            }))
            .unwrap(),
            ..ChangeRequest::default()
        },
    )
    .await
    .unwrap();
    let out = w
        .real(
            &w.assistant,
            "search_setup_guides",
            json!({"query": "level the bed", "printer_id": p, "limit": 20}),
        )
        .await
        .unwrap();
    schema::validate(&def("search_setup_guides").output_schema, &out.result).unwrap();
    let results = out.result["results"].as_array().unwrap();
    assert_eq!(results[0]["guide_id"], "marlin-manual-levelling");
    assert!(
        out.summary.contains("marlin-manual-levelling"),
        "{}",
        out.summary
    );
    for r in results {
        let applies: Vec<&str> = r["applies_to"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap())
            .collect();
        assert!(
            applies
                .iter()
                .any(|a| ["any", "marlin", "creality-ender-3"].contains(a)),
            "{} is only for other firmware",
            r["guide_id"]
        );
    }

    // Read it whole through the tool; an unknown guide is not found.
    let out = w
        .real(
            &w.assistant,
            "read_setup_guide",
            json!({"guide_id": "marlin-manual-levelling"}),
        )
        .await
        .unwrap();
    schema::validate(&def("read_setup_guide").output_schema, &out.result).unwrap();
    assert!(!out.result["sources"].as_array().unwrap().is_empty());
    let err = w
        .real(
            &w.assistant,
            "read_setup_guide",
            json!({"guide_id": "no-such-guide"}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "not_found");
}

/// The guide tools are `view`: a grant left with `view` only (the kill
/// switch) reads them, for any printer (ADR-0059: every agent reaches every
/// printer), and no match is an empty list.
#[tokio::test]
async fn guide_tools_are_view_and_respect_the_allow_list() {
    let w = World::new().await;
    let _p = w.add_printer("Ender 3").await;
    let other = w.add_printer("Voron").await;
    let agent = w.grant().await;
    w.change_grant(&agent, "suspended", json!(true)).await;
    let out = w
        .real(&agent, "search_setup_guides", json!({"query": "stringing"}))
        .await
        .unwrap();
    assert_eq!(out.result["results"][0]["guide_id"], "stringing");
    w.real(
        &agent,
        "search_setup_guides",
        json!({"query": "stringing", "printer_id": other}),
    )
    .await
    .unwrap();
    let out = w
        .real(&agent, "search_setup_guides", json!({"query": "zzzz"}))
        .await
        .unwrap();
    assert_eq!(out.result["results"], json!([]));
}
