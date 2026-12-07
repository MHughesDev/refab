//! What the actor asks to do, grouped into the action classes of the safety
//! policy ("Action classes"), and the facts about a job a start needs.

use refab_config::{BuildVolume, GrantScope, RemoteAction};
use refab_protocol::events::Heater;
use refab_protocol::{JobId, Timestamp, UserId};

/// The action classes of the safety policy, each with its default rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ActionClass {
    /// Status, telemetry, camera: allowed for granted scopes.
    Observe,
    /// Design, upload, slice, queue: allowed for granted scopes.
    Prepare,
    /// Start a queued print: a person, unless auto-approved within limits.
    Start,
    /// Pause, cancel, turning a heater off: allowed (stopping is the safe
    /// direction).
    Control,
    /// Resume: allowed after a plain pause, a person after a fault.
    Resume,
    /// Set a temperature, home, move: within caps, printer idle or paused.
    HeatMove,
    /// Raw G-code: off unless the user enabled it for the printer.
    RawGcode,
    /// Approve, deny, bed-clear, Stop Printer, the kill switch, secrets,
    /// and the tray-only actions: never through any agent.
    HumanOnly,
}

/// An action only a person may take, in human-only UI (safety policy,
/// "Human-only actions"; ADR-0021, ADR-0022). The tray-only ones
/// ([`HumanOnlyAction::is_tray_only`]) are for a person at the PC, never a
/// paired phone. Settings and grant changes have their own entry points
/// ([`crate::decide_settings_change`], [`crate::decide_grant_change`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HumanOnlyAction {
    /// Approve a job.
    Approve,
    /// Deny a job.
    Deny,
    /// Confirm the bed is clear for this print.
    ConfirmBedClear,
    /// Stop Printer (`printer.emergency_stop`).
    StopPrinter,
    /// The kill switch.
    KillSwitch,
    /// Enter or read a printer access code, pairing code or other secret.
    Secret,
    /// Tick or untick "Allow auto-approve" for a printer (tray only).
    AllowAutoApprove,
    /// Pair a phone: show the QR code (tray only).
    PairPhone,
    /// Remove a paired phone (tray only).
    RemovePhone,
    /// Create, edit or revoke an agent grant (tray only).
    ManageGrants,
    /// Turn the remote link on or off, a phone's remote access on or off,
    /// or disconnect a phone's remote connections (tray only; ADR-0055).
    RemoteLink,
    /// Turn on or off adding USB printers by themselves as they are found
    /// (`printers.auto_add_usb`, tray only; W-09, ADR-0058).
    AutoAddPrinters,
    /// Send raw G-code. No scope covers it (ADR-0059: no tool sends raw
    /// G-code), so it is refused to every agent; a person still needs
    /// `safety.raw_gcode_allowed` on the printer.
    RawGcode,
}

impl HumanOnlyAction {
    pub(crate) fn text(self) -> &'static str {
        match self {
            HumanOnlyAction::Approve => "approving a job",
            HumanOnlyAction::Deny => "denying a job",
            HumanOnlyAction::ConfirmBedClear => "confirming the bed is clear",
            HumanOnlyAction::StopPrinter => "Stop Printer",
            HumanOnlyAction::KillSwitch => "the kill switch",
            HumanOnlyAction::Secret => "entering or reading a secret",
            HumanOnlyAction::AllowAutoApprove => "ticking \"Allow auto-approve\"",
            HumanOnlyAction::PairPhone => "pairing a phone",
            HumanOnlyAction::RemovePhone => "removing a paired phone",
            HumanOnlyAction::ManageGrants => "creating, editing or revoking an agent grant",
            HumanOnlyAction::RemoteLink => "turning remote access on or off",
            HumanOnlyAction::AutoAddPrinters => {
                "turning adding USB printers by themselves on or off"
            }
            HumanOnlyAction::RawGcode => "sending raw G-code",
        }
    }

    /// Done only in the tray on the PC, never from a paired phone (safety
    /// policy, "Human-only actions": the "Allow auto-approve" tick, pairing
    /// and removing phones, and agent grants).
    pub fn is_tray_only(self) -> bool {
        matches!(
            self,
            HumanOnlyAction::AllowAutoApprove
                | HumanOnlyAction::RemoteLink
                | HumanOnlyAction::PairPhone
                | HumanOnlyAction::RemovePhone
                | HumanOnlyAction::ManageGrants
                | HumanOnlyAction::AutoAddPrinters
        )
    }
}

/// A person's approval of this job (an Approve tap, or a Resume tap after a
/// fault), recorded by the API and passed in. It is the `human` approval of
/// the token the API then mints.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HumanApproval {
    /// The person who tapped (the tray's ID or the phone's).
    pub by_user: UserId,
    /// When.
    pub at: Timestamp,
}

/// What the policy needs to know about a job to start it.
#[derive(Clone, Debug, PartialEq)]
pub struct JobFacts {
    /// The job.
    pub job_id: JobId,
    /// Material, e.g. `PETG`.
    pub material: String,
    /// Highest nozzle temperature in the G-code, °C.
    pub nozzle_c: u16,
    /// Highest bed temperature in the G-code, °C.
    pub bed_c: u16,
    /// Estimated print duration, s (the slicer's estimate); `None` when the
    /// G-code has none: an auto-approve duration limit then cannot hold.
    pub duration_s: Option<u32>,
    /// The job's extents, mm; `None` if not known.
    pub extents_mm: Option<BuildVolume>,
    /// The nozzle diameter it was sliced for, mm; `None` if not known.
    pub nozzle_diameter_mm: Option<f64>,
}

/// A request to start a job.
#[derive(Clone, Debug, PartialEq)]
pub struct StartRequest {
    /// The job.
    pub job: JobFacts,
    /// A person's approval of this job, if they gave one.
    pub human_approval: Option<HumanApproval>,
}

/// What the actor asks to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Read status, telemetry, jobs, settings, the activity log (`view`).
    View,
    /// A camera snapshot or stream (`view`, and `camera` allowed on the printer).
    Camera,
    /// Designs and uploads (`design`).
    Design,
    /// Slice, queue, calibrate, discover, propose a printer (`prepare`).
    Prepare,
    /// Start a queued job (`print`).
    Start(StartRequest),
    /// Pause a job (`control`).
    Pause,
    /// Cancel a job (`control`).
    Cancel,
    /// Resume a paused job (`control`). The pause reason is the printer's
    /// reported state, not a claim of the caller.
    Resume {
        /// A person's approval of this resume, if they gave one.
        human_approval: Option<HumanApproval>,
    },
    /// Set a heater target (`control`).
    SetTemperature {
        /// The heater.
        heater: Heater,
        /// Target, °C; 0 turns it off.
        target_c: f64,
    },
    /// Home axes (`control`).
    Home,
    /// Move axes (`control`).
    Move,
    /// Ask the printer a named read-only question (`view`): firmware,
    /// position, endstops, temperatures, settings or the bed mesh. Never
    /// G-code text; needs the printer idle or paused.
    Query,
    /// One line of raw G-code: a person's only (no agent scope covers it,
    /// ADR-0059), and only with `safety.raw_gcode_allowed`.
    RawGcode,
    /// An action only a person may take.
    HumanOnly(HumanOnlyAction),
}

impl Action {
    /// The action's class.
    pub fn class(&self) -> ActionClass {
        match self {
            Action::View | Action::Camera | Action::Query => ActionClass::Observe,
            Action::Design | Action::Prepare => ActionClass::Prepare,
            Action::Start(_) => ActionClass::Start,
            Action::Pause | Action::Cancel => ActionClass::Control,
            // A target of 0 turns the heater off: stop-direction, as the
            // bridge's gate classes it (safety policy, layer 1, check 4).
            Action::SetTemperature { .. } if self.is_heater_off() => ActionClass::Control,
            Action::Resume { .. } => ActionClass::Resume,
            Action::SetTemperature { .. } | Action::Home | Action::Move => ActionClass::HeatMove,
            Action::RawGcode => ActionClass::RawGcode,
            Action::HumanOnly(_) => ActionClass::HumanOnly,
        }
    }

    /// The grant scope an agent needs; `None` for a human-only action.
    pub fn scope(&self) -> Option<GrantScope> {
        self.required_scope().ok()
    }

    /// The grant scope an agent needs, or the human-only action no scope
    /// covers.
    pub fn required_scope(&self) -> Result<GrantScope, HumanOnlyAction> {
        Ok(match self {
            Action::View | Action::Camera | Action::Query => GrantScope::View,
            Action::Design => GrantScope::Design,
            Action::Prepare => GrantScope::Prepare,
            Action::Start(_) => GrantScope::Print,
            Action::Pause
            | Action::Cancel
            | Action::Resume { .. }
            | Action::SetTemperature { .. }
            | Action::Home
            | Action::Move => GrantScope::Control,
            Action::RawGcode => return Err(HumanOnlyAction::RawGcode),
            Action::HumanOnly(a) => return Err(*a),
        })
    }

    /// The printer's allowed remote action this needs, if any. Stop-direction
    /// actions are always allowed; raw G-code has its own switch.
    pub fn remote_action(&self) -> Option<RemoteAction> {
        match self {
            Action::Camera => Some(RemoteAction::Camera),
            Action::Start(_) => Some(RemoteAction::Start),
            Action::Resume { .. } => Some(RemoteAction::Resume),
            Action::SetTemperature { .. } if self.is_heater_off() => None,
            Action::SetTemperature { .. } => Some(RemoteAction::Heat),
            Action::Home | Action::Move => Some(RemoteAction::Move),
            _ => None,
        }
    }

    /// Is it a heater target of 0, which turns the heater off? Stop-direction:
    /// allowed in any printer state, needing no `heat` entry (safety policy,
    /// "Server policy (layer 1)", checks 4 and 5; gate rules 5 and 8).
    pub fn is_heater_off(&self) -> bool {
        matches!(self, Action::SetTemperature { target_c, .. } if *target_c == 0.0)
    }

    /// Is it stop-direction (pause, cancel, a heater off)? Never refused for
    /// the printer's state, its enabled switch or its allowed remote actions.
    pub fn is_stop_direction(&self) -> bool {
        self.class() == ActionClass::Control
    }

    /// Does the action need a printer?
    pub fn needs_printer(&self) -> bool {
        !matches!(
            self,
            Action::View | Action::Design | Action::Prepare | Action::HumanOnly(_)
        )
    }

    /// Is it a physical action (it can heat, move or start something)? These
    /// need the printer enabled.
    pub fn is_physical(&self) -> bool {
        matches!(
            self.class(),
            ActionClass::Start
                | ActionClass::Resume
                | ActionClass::HeatMove
                | ActionClass::RawGcode
        )
    }

    /// A short name for the activity log, e.g. `start`.
    pub fn name(&self) -> &'static str {
        match self {
            Action::View => "view",
            Action::Camera => "camera",
            Action::Design => "design",
            Action::Prepare => "prepare",
            Action::Start(_) => "start",
            Action::Pause => "pause",
            Action::Cancel => "cancel",
            Action::Resume { .. } => "resume",
            Action::SetTemperature { .. } => "set_temperature",
            Action::Home => "home",
            Action::Move => "move",
            Action::Query => "query",
            Action::RawGcode => "raw_gcode",
            Action::HumanOnly(a) => match a {
                HumanOnlyAction::Approve => "approve",
                HumanOnlyAction::Deny => "deny",
                HumanOnlyAction::ConfirmBedClear => "confirm_bed_clear",
                HumanOnlyAction::StopPrinter => "stop_printer",
                HumanOnlyAction::KillSwitch => "kill_switch",
                HumanOnlyAction::Secret => "secret",
                HumanOnlyAction::AllowAutoApprove => "allow_auto_approve",
                HumanOnlyAction::PairPhone => "pair_phone",
                HumanOnlyAction::RemovePhone => "remove_phone",
                HumanOnlyAction::ManageGrants => "manage_grants",
                HumanOnlyAction::RemoteLink => "remote_link",
                HumanOnlyAction::AutoAddPrinters => "auto_add_printers",
                HumanOnlyAction::RawGcode => "raw_gcode",
            },
        }
    }
}
