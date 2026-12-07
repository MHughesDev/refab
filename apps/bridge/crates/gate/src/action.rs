//! Which action class a command belongs to (safety policy, "Action classes").

use refab_config::RemoteAction;
use refab_protocol::CommandBody;

/// The class of a command, for the gate rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ActionClass {
    /// Pause, cancel, emergency stop, and a heater set to 0 (off): the safe
    /// direction. Rules 3, 4, 5, 8 and 9 never refuse them; expiry and
    /// dedupe still apply.
    Stop,
    /// `job.start`.
    Start,
    /// `job.resume`.
    Resume,
    /// `printer.set_temperature` with a target other than 0.
    Heat,
    /// `printer.home`, `printer.move`.
    Move,
    /// `printer.gcode`: may heat and move, so it is treated as physical.
    RawGcode,
    /// Snapshots and streams.
    Camera,
    /// `printer.query`: one named, read-only question (Observe class).
    /// Needs the printer idle or paused (rule 8), nothing else.
    Query,
    /// Configuration and housekeeping that moves nothing: `printer.add`,
    /// `printer.update`, `printer.remove`, `job.prepare`, `config.sync`,
    /// `discovery.scan`, `discovery.probe` (M2), `bridge.update_available`.
    Manage,
}

impl ActionClass {
    /// The class of `body`.
    pub fn of(body: &CommandBody) -> Self {
        match body {
            CommandBody::JobPause(_)
            | CommandBody::JobCancel(_)
            | CommandBody::PrinterEmergencyStop(_) => ActionClass::Stop,
            CommandBody::JobStart(_) => ActionClass::Start,
            CommandBody::JobResume(_) => ActionClass::Resume,
            CommandBody::PrinterSetTemperature(t) if t.target_c == 0.0 => ActionClass::Stop,
            CommandBody::PrinterSetTemperature(_) => ActionClass::Heat,
            CommandBody::PrinterHome(_) | CommandBody::PrinterMove(_) => ActionClass::Move,
            CommandBody::PrinterGcode(_) => ActionClass::RawGcode,
            CommandBody::PrinterQuery(_) => ActionClass::Query,
            CommandBody::CameraRequestSnapshot(_) | CommandBody::CameraStreamStart(_) => {
                ActionClass::Camera
            }
            CommandBody::PrinterAdd(_)
            | CommandBody::PrinterUpdate(_)
            | CommandBody::PrinterRemove(_)
            | CommandBody::JobPrepare(_)
            | CommandBody::ConfigSync(_)
            | CommandBody::DiscoveryScan(_)
            | CommandBody::DiscoveryProbe(_)
            | CommandBody::BridgeUpdateAvailable(_) => ActionClass::Manage,
        }
    }

    /// Heats, moves, starts or resumes: refused under clock skew (rule 3)
    /// and before settings are synced (rule 4).
    pub fn is_physical(self) -> bool {
        matches!(
            self,
            ActionClass::Start
                | ActionClass::Resume
                | ActionClass::Heat
                | ActionClass::Move
                | ActionClass::RawGcode
        )
    }

    /// The entry of `safety.allowed_remote_actions` it needs (rule 5).
    /// `None` for classes that are always allowed or governed otherwise.
    pub fn remote_action(self) -> Option<RemoteAction> {
        match self {
            ActionClass::Start => Some(RemoteAction::Start),
            ActionClass::Resume => Some(RemoteAction::Resume),
            ActionClass::Heat => Some(RemoteAction::Heat),
            ActionClass::Move => Some(RemoteAction::Move),
            ActionClass::Camera => Some(RemoteAction::Camera),
            ActionClass::Stop
            | ActionClass::RawGcode
            | ActionClass::Manage
            | ActionClass::Query => None,
        }
    }
}
