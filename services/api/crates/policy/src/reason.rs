//! Why a request needs a person or is refused. Every reason has a
//! machine-readable code, names the setting or limit involved where there is
//! one, and reads as a sentence for the agent and the user (safety policy,
//! "Server policy (layer 1)").

use std::fmt;

use refab_config::{ClockTime, GrantScope, RemoteAction, TimeWindow};
use refab_protocol::events::{Heater, PauseReason};
use refab_protocol::{AgentId, PrinterId, Timestamp, UserId};

use crate::action::HumanOnlyAction;
use crate::settings::SettingsLink;

/// A fact the policy needs but nobody has reported or filled in yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnknownFact {
    /// The printer's build volume (machine profile or detected).
    PrinterBuildVolume,
    /// The printer's nozzle diameter (machine profile).
    PrinterNozzle,
    /// The material loaded in the printer.
    LoadedMaterial,
    /// The job's extents.
    JobSize,
    /// The nozzle diameter the job was sliced for.
    JobNozzle,
}

impl UnknownFact {
    fn text(self) -> &'static str {
        match self {
            UnknownFact::PrinterBuildVolume => "the printer's build volume",
            UnknownFact::PrinterNozzle => "the printer's nozzle diameter",
            UnknownFact::LoadedMaterial => "the material loaded in the printer",
            UnknownFact::JobSize => "the job's size",
            UnknownFact::JobNozzle => "the nozzle the job was sliced for",
        }
    }

    fn key(self) -> &'static str {
        match self {
            UnknownFact::PrinterBuildVolume => "machine.build_volume_mm",
            UnknownFact::PrinterNozzle => "machine.nozzle_diameter_mm",
            UnknownFact::LoadedMaterial => "materials_loaded",
            UnknownFact::JobSize => "job.extents_mm",
            UnknownFact::JobNozzle => "job.nozzle_diameter_mm",
        }
    }
}

/// Why the policy did not simply allow a request.
#[derive(Clone, Debug, PartialEq)]
pub enum Reason {
    // ------------------------------------------------ 1. authenticated actor
    /// No valid credential: not the tray, not a paired phone, not an agent
    /// grant token.
    Unauthenticated,
    /// The phone was removed in the tray; its credential no longer counts.
    PhoneRemoved {
        /// The phone's person ID.
        user: UserId,
    },
    /// The agent's grant is revoked.
    GrantRevoked {
        /// The agent.
        agent: AgentId,
    },

    // ------------------------------------------------ 2. scopes
    /// The grant does not include the scope.
    MissingScope {
        /// The scope the action needs.
        scope: GrantScope,
    },
    /// The grant has the scope, but it is suspended by the kill switch.
    SuspendedByKillSwitch {
        /// The scope the action needs.
        scope: GrantScope,
    },
    /// Only a person may do this, never an agent.
    HumanOnly {
        /// The action.
        action: HumanOnlyAction,
    },
    /// Only a person at the PC may do this, in the tray; never from a
    /// paired phone.
    TrayOnly {
        /// The action.
        action: HumanOnlyAction,
    },
    /// An agent asked to change a field only a person (or only the tray on
    /// the PC) may change.
    SettingsChangeRefused {
        /// The field key.
        key: String,
        /// Where the user can change it.
        link: SettingsLink,
    },

    // ------------------------------------------------ 3. allow-list
    /// The action needs a printer and none was named.
    PrinterRequired,
    /// The printer does not exist on this install.
    PrinterNotOnInstall {
        /// The printer.
        printer: PrinterId,
    },
    /// The printer is not in the grant's allow-list.
    PrinterNotAllowed {
        /// The printer.
        printer: PrinterId,
    },

    // ------------------------------------------------ 4. enabled and schedule
    /// The printer is disabled.
    PrinterDisabled,
    /// Heat, move and raw G-code need the printer idle or paused.
    PrinterNotIdleOrPaused {
        /// The printer's state, e.g. `printing`.
        state: &'static str,
    },
    /// A resume needs the printer paused.
    NotPaused {
        /// The printer's state.
        state: &'static str,
    },
    /// Outside the printer's start schedule.
    OutsideSchedule {
        /// The schedule.
        window: TimeWindow,
        /// The local time.
        local: ClockTime,
    },
    /// Inside the location's quiet hours with no starts.
    QuietHours {
        /// The quiet hours.
        window: TimeWindow,
        /// The local time.
        local: ClockTime,
    },
    /// A time window is set but the install's time zone is not known.
    TimeZoneUnknown {
        /// The key of the window that cannot be checked.
        limit: &'static str,
    },

    // ------------------------------------------------ 5. fits the printer
    /// The action is not in the printer's allowed remote actions.
    ActionNotAllowed {
        /// The action.
        action: RemoteAction,
    },
    /// Raw G-code is off for this printer.
    RawGcodeOff,
    /// No temperature cap is known for this heater.
    CapUnknown {
        /// The heater.
        heater: Heater,
    },
    /// A temperature over the effective cap.
    OverCap {
        /// The heater.
        heater: Heater,
        /// The temperature asked for, °C.
        value_c: f64,
        /// The cap, °C.
        cap_c: u16,
    },
    /// A heater target that is not a temperature (negative or not a number).
    InvalidTarget {
        /// The heater.
        heater: Heater,
    },
    /// The job was sliced for another nozzle.
    NozzleMismatch {
        /// The job's nozzle, mm.
        job_mm: f64,
        /// The printer's nozzle, mm.
        printer_mm: f64,
    },
    /// The job does not fit the build volume.
    TooLarge {
        /// `x`, `y` or `z`.
        axis: char,
        /// The job's extent, mm.
        job_mm: f64,
        /// The printer's build volume, mm.
        max_mm: f64,
    },
    /// The job's material is not loaded.
    MaterialNotLoaded {
        /// The job's material.
        material: String,
        /// What is loaded.
        loaded: Vec<String>,
    },
    /// A fact the fit check needs is not known: a person must look.
    Unknown {
        /// The fact.
        fact: UnknownFact,
    },

    // ------------------------------------------------ 6. approval mode
    /// The printer is in `always_ask`.
    AlwaysAsk,
    /// `auto_approve` without the standing bed-clear acknowledgment.
    AutoApproveAckMissing,
    /// The standing bed-clear acknowledgment is 7 days old or more
    /// (ADR-0047): the printer is no longer in auto-approve.
    AutoApproveAckExpired {
        /// When it was given.
        at: Timestamp,
    },
    /// The agent is not on the printer's auto-approve list.
    AgentNotAutoApproved {
        /// The agent.
        agent: AgentId,
    },
    /// "Allow auto-approve" is not ticked for the printer in the tray on the PC.
    AutoApproveNotAllowedLocally,
    /// The job's material is not an auto-approved one.
    MaterialNotAutoApproved {
        /// The job's material.
        material: String,
        /// The auto-approved materials.
        allowed: Vec<String>,
    },
    /// A temperature over the auto-approve limit.
    OverAutoApproveTemp {
        /// The heater.
        heater: Heater,
        /// The job's temperature, °C.
        value_c: u16,
        /// The limit, °C.
        limit_c: u16,
    },
    /// A print longer than the auto-approve limit.
    OverAutoApproveDuration {
        /// The job's estimated duration, s.
        value_s: u32,
        /// The limit, s.
        limit_s: u32,
    },
    /// The job has no estimated print time: the duration limit cannot hold
    /// (ADR-0047).
    DurationUnknown,
    /// The printer has had its most standing starts in the last 24 hours
    /// (`auto_approve.max_jobs_per_day`, ADR-0047).
    DailyLimitReached {
        /// Standing starts in the last 24 hours.
        count: u32,
        /// The limit.
        limit: u32,
    },
    /// Outside the auto-approve hours.
    OutsideAllowedHours {
        /// The allowed hours.
        window: TimeWindow,
        /// The local time.
        local: ClockTime,
    },
    /// A resume after a fault: always a person, in every mode.
    FaultResume {
        /// Why the printer paused.
        reason: PauseReason,
    },
    /// Under `auto_approve`, a set-up value the policy relies on was last
    /// written by an agent and no person has confirmed it (ADR-0037).
    UnconfirmedSetupValue {
        /// The key, e.g. `machine.nozzle_diameter_mm`.
        key: String,
    },

    // ------------------------------------------------ settings values
    /// A settings write a person may make, but with a value the rules refuse.
    InvalidSetting {
        /// The field key.
        key: String,
        /// The `refab-config` refusal code, e.g. `over_cap`.
        code: &'static str,
        /// The refusal, as a sentence.
        detail: String,
    },
}

fn heater_name(h: Heater) -> &'static str {
    match h {
        Heater::Nozzle => "nozzle",
        Heater::Bed => "bed",
        Heater::Chamber => "chamber",
    }
}

fn scope_name(s: GrantScope) -> &'static str {
    match s {
        GrantScope::View => "view",
        GrantScope::Design => "design",
        GrantScope::Prepare => "prepare",
        GrantScope::Print => "print",
        GrantScope::Control => "control",
    }
}

fn action_name(a: RemoteAction) -> &'static str {
    match a {
        RemoteAction::Start => "start",
        RemoteAction::Resume => "resume",
        RemoteAction::Heat => "heat",
        RemoteAction::Move => "move",
        RemoteAction::Camera => "camera",
    }
}

fn pause_text(r: PauseReason) -> &'static str {
    match r {
        PauseReason::Command => "a plain pause",
        PauseReason::Runout => "a filament runout",
        PauseReason::Thermal => "a thermal warning",
        PauseReason::Error => "a printer error",
        PauseReason::FailedPrint => "failed-print detection",
        PauseReason::Interrupted => "an interrupted USB print",
        PauseReason::Panel => "a pause on the printer itself",
    }
}

/// Seconds as `9 h 30 min`, `45 min` or `30 s`.
pub(crate) fn duration_text(s: u32) -> String {
    let (h, m) = (s / 3600, s % 3600 / 60);
    match (h, m) {
        (0, 0) => format!("{s} s"),
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// A temperature without a trailing `.0`.
fn temp_text(c: f64) -> String {
    if c.fract() == 0.0 && c.abs() < 1e6 {
        format!("{c:.0}")
    } else {
        format!("{c}")
    }
}

fn mm_text(v: f64) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

fn list_text(items: &[String]) -> String {
    if items.is_empty() {
        "none".into()
    } else {
        items.join(", ")
    }
}

impl Reason {
    /// The machine-readable code, e.g. `auto_approve_limit`.
    pub fn code(&self) -> &'static str {
        match self {
            Reason::Unauthenticated => "unauthenticated",
            Reason::PhoneRemoved { .. } => "phone_removed",
            Reason::GrantRevoked { .. } => "grant_revoked",
            Reason::MissingScope { .. } => "missing_scope",
            Reason::SuspendedByKillSwitch { .. } => "suspended_by_kill_switch",
            Reason::HumanOnly { .. } => "human_only",
            Reason::TrayOnly { .. } => "tray_only",
            Reason::SettingsChangeRefused { .. } => "settings_change_refused",
            Reason::PrinterRequired => "printer_required",
            Reason::PrinterNotOnInstall { .. } => "printer_not_on_install",
            Reason::PrinterNotAllowed { .. } => "printer_not_allowed",
            Reason::PrinterDisabled => "printer_disabled",
            Reason::PrinterNotIdleOrPaused { .. } => "printer_not_idle",
            Reason::NotPaused { .. } => "not_paused",
            Reason::OutsideSchedule { .. } => "outside_schedule",
            Reason::QuietHours { .. } => "quiet_hours",
            // Allowed hours with no known time zone do not hold (ADR-0047).
            Reason::TimeZoneUnknown {
                limit: "auto_approve.allowed_hours",
            } => "outside_allowed_hours",
            Reason::TimeZoneUnknown { .. } => "time_zone_unknown",
            Reason::ActionNotAllowed { .. } => "action_not_allowed",
            Reason::RawGcodeOff => "raw_gcode_off",
            Reason::CapUnknown { .. } => "cap_unknown",
            Reason::OverCap { .. } => "over_cap",
            Reason::InvalidTarget { .. } => "invalid_target",
            Reason::NozzleMismatch { .. } => "nozzle_mismatch",
            Reason::TooLarge { .. } => "too_large",
            Reason::MaterialNotLoaded { .. } => "material_not_loaded",
            Reason::Unknown { .. } => "fact_unknown",
            Reason::AlwaysAsk => "approval_required",
            Reason::AutoApproveAckMissing => "auto_approve_ack_missing",
            Reason::AutoApproveAckExpired { .. } => "auto_approve_ack_expired",
            Reason::AgentNotAutoApproved { .. } => "agent_not_auto_approved",
            Reason::AutoApproveNotAllowedLocally => "auto_approve_off_on_pc",
            Reason::MaterialNotAutoApproved { .. } => "material_not_auto_approved",
            Reason::OverAutoApproveTemp { .. } => "over_auto_approve_limit",
            Reason::OverAutoApproveDuration { .. } | Reason::DurationUnknown => {
                "duration_over_limit"
            }
            Reason::OutsideAllowedHours { .. } => "outside_allowed_hours",
            Reason::DailyLimitReached { .. } => "daily_limit_reached",
            Reason::FaultResume { .. } => "fault_resume_needs_human",
            Reason::UnconfirmedSetupValue { .. } => "unconfirmed_setup_value",
            Reason::InvalidSetting { .. } => "invalid_setting",
        }
    }

    /// The key of the setting or limit involved, where there is one, e.g.
    /// `auto_approve.max_bed_c`.
    pub fn limit(&self) -> Option<&str> {
        let key = match self {
            Reason::MissingScope { .. } | Reason::SuspendedByKillSwitch { .. } => "scopes",
            Reason::GrantRevoked { .. } => "revoked",
            Reason::SettingsChangeRefused { key, .. }
            | Reason::InvalidSetting { key, .. }
            | Reason::UnconfirmedSetupValue { key } => {
                return Some(key);
            }
            Reason::PrinterNotAllowed { .. } => "printers",
            Reason::PrinterDisabled => "identity.enabled",
            Reason::OutsideSchedule { .. } => "queue.schedule",
            Reason::QuietHours { .. } => "quiet_hours",
            Reason::TimeZoneUnknown { .. } => "time_zone",
            Reason::ActionNotAllowed { .. } => "safety.allowed_remote_actions",
            Reason::RawGcodeOff => "safety.raw_gcode_allowed",
            Reason::CapUnknown { heater } | Reason::OverCap { heater, .. } => match heater {
                Heater::Nozzle => "safety.max_nozzle_c",
                Heater::Bed => "safety.max_bed_c",
                Heater::Chamber => return None,
            },
            Reason::NozzleMismatch { .. } => "machine.nozzle_diameter_mm",
            Reason::TooLarge { .. } => "machine.build_volume_mm",
            Reason::MaterialNotLoaded { .. } => "materials_loaded",
            Reason::Unknown { fact } => fact.key(),
            Reason::AlwaysAsk => "approval_mode",
            Reason::AutoApproveAckMissing | Reason::AutoApproveAckExpired { .. } => {
                "auto_approve.bed_clear_ack"
            }
            Reason::DurationUnknown => "auto_approve.max_duration_s",
            Reason::DailyLimitReached { .. } => "auto_approve.max_jobs_per_day",
            Reason::AgentNotAutoApproved { .. } => "auto_approve.allowed_agents",
            Reason::AutoApproveNotAllowedLocally => "allow_auto_approve",
            Reason::MaterialNotAutoApproved { .. } => "auto_approve.materials",
            Reason::OverAutoApproveTemp { heater, .. } => match heater {
                Heater::Bed => "auto_approve.max_bed_c",
                _ => "auto_approve.max_nozzle_c",
            },
            Reason::OverAutoApproveDuration { .. } => "auto_approve.max_duration_s",
            Reason::OutsideAllowedHours { .. } => "auto_approve.allowed_hours",
            Reason::Unauthenticated
            | Reason::PhoneRemoved { .. }
            | Reason::HumanOnly { .. }
            | Reason::TrayOnly { .. }
            | Reason::PrinterRequired
            | Reason::PrinterNotOnInstall { .. }
            | Reason::PrinterNotIdleOrPaused { .. }
            | Reason::NotPaused { .. }
            | Reason::InvalidTarget { .. }
            | Reason::FaultResume { .. } => return None,
        };
        Some(key)
    }

    /// Does the reason clear with time alone (a schedule or quiet hours)?
    /// The API may then keep a job queued and check it again later instead
    /// of failing it.
    pub fn clears_with_time(&self) -> bool {
        matches!(
            self,
            Reason::OutsideSchedule { .. }
                | Reason::QuietHours { .. }
                | Reason::OutsideAllowedHours { .. }
        )
    }
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Reason::Unauthenticated => write!(
                f,
                "the request carries no valid credential of the tray, a paired phone or an agent grant"
            ),
            Reason::PhoneRemoved { user } => write!(
                f,
                "the phone {user} was removed in the tray; pair it again to use it"
            ),
            Reason::GrantRevoked { agent } => write!(f, "the agent grant {agent} is revoked"),
            Reason::MissingScope { scope } => write!(
                f,
                "the agent access level does not include the {} scope; a person can choose Full in the Refab app",
                scope_name(*scope)
            ),
            Reason::SuspendedByKillSwitch { scope } => write!(
                f,
                "the {} scope is suspended by the kill switch; only view remains until the user re-enables agents",
                scope_name(*scope)
            ),
            Reason::HumanOnly { action } => {
                write!(f, "{} is for a person only, never an agent", action.text())
            }
            Reason::TrayOnly { action } => write!(
                f,
                "{} is done only in the tray on the PC, not from a phone",
                action.text()
            ),
            Reason::SettingsChangeRefused { key, link } => write!(
                f,
                "{key} can be changed only by a person; they can open {} in the app or the tray to change it",
                link.path()
            ),
            Reason::PrinterRequired => write!(f, "this action needs a printer"),
            Reason::PrinterNotOnInstall { printer } => {
                write!(f, "printer {printer} is not on this install")
            }
            Reason::PrinterNotAllowed { printer } => write!(
                f,
                "printer {printer} is not in the agent's printer allow-list"
            ),
            Reason::PrinterDisabled => write!(f, "the printer is disabled"),
            Reason::PrinterNotIdleOrPaused { state } => write!(
                f,
                "the printer is {state}; heating, moving and raw G-code need it idle or paused"
            ),
            Reason::NotPaused { state } => write!(f, "the printer is {state}, not paused"),
            Reason::OutsideSchedule { window, local } => write!(
                f,
                "it is {local}, outside the printer's start schedule {}–{}",
                window.start, window.end
            ),
            Reason::QuietHours { window, local } => write!(
                f,
                "it is {local}, inside the quiet hours {}–{} with no starts",
                window.start, window.end
            ),
            Reason::TimeZoneUnknown { limit } => write!(
                f,
                "the install's time zone is not known, so {limit} cannot be checked"
            ),
            Reason::ActionNotAllowed { action } => write!(
                f,
                "{} is not in this printer's allowed remote actions",
                action_name(*action)
            ),
            Reason::RawGcodeOff => write!(f, "raw G-code is off for this printer"),
            Reason::CapUnknown { heater } => write!(
                f,
                "no {} temperature cap is known, so heating is refused",
                heater_name(*heater)
            ),
            Reason::OverCap {
                heater,
                value_c,
                cap_c,
            } => write!(
                f,
                "{} temperature {} °C is over the {cap_c} °C cap",
                heater_name(*heater),
                temp_text(*value_c)
            ),
            Reason::InvalidTarget { heater } => {
                write!(f, "that is not a valid {} target", heater_name(*heater))
            }
            Reason::NozzleMismatch { job_mm, printer_mm } => write!(
                f,
                "the job is sliced for a {} mm nozzle; the printer has {} mm",
                mm_text(*job_mm),
                mm_text(*printer_mm)
            ),
            Reason::TooLarge {
                axis,
                job_mm,
                max_mm,
            } => write!(
                f,
                "the job is {} mm in {axis}, over the printer's {} mm",
                mm_text(*job_mm),
                mm_text(*max_mm)
            ),
            Reason::MaterialNotLoaded { material, loaded } => write!(
                f,
                "{material} is not loaded (loaded: {})",
                list_text(loaded)
            ),
            Reason::Unknown { fact } => {
                write!(f, "{} is not known, so a person must check", fact.text())
            }
            Reason::AlwaysAsk => write!(
                f,
                "this printer is in always_ask: every start needs a person's approval"
            ),
            Reason::AutoApproveAckMissing => {
                write!(f, "auto-approve has no standing bed-clear acknowledgment")
            }
            Reason::AutoApproveAckExpired { at } => write!(
                f,
                "the standing bed-clear acknowledgment of {at} is 7 days old; a person renews it"
            ),
            Reason::DurationUnknown => write!(
                f,
                "the print time is not known, so it cannot be within the auto-approve limit"
            ),
            Reason::DailyLimitReached { count, limit } => write!(
                f,
                "{count} prints started on their own in the last 24 hours; the auto-approve limit is {limit}"
            ),
            Reason::AgentNotAutoApproved { agent } => write!(
                f,
                "agent {agent} is not on this printer's auto-approve list"
            ),
            Reason::AutoApproveNotAllowedLocally => write!(
                f,
                "\"Allow auto-approve\" is not ticked for this printer on the PC"
            ),
            Reason::MaterialNotAutoApproved { material, allowed } => write!(
                f,
                "{material} is not an auto-approved material (allowed: {})",
                list_text(allowed)
            ),
            Reason::OverAutoApproveTemp {
                heater,
                value_c,
                limit_c,
            } => write!(
                f,
                "{} temperature {value_c} °C is over the {limit_c} °C auto-approve limit",
                heater_name(*heater)
            ),
            Reason::OverAutoApproveDuration { value_s, limit_s } => write!(
                f,
                "print duration {} is over the {} auto-approve limit",
                duration_text(*value_s),
                duration_text(*limit_s)
            ),
            Reason::OutsideAllowedHours { window, local } => write!(
                f,
                "it is {local}, outside the auto-approve hours {}–{}",
                window.start, window.end
            ),
            Reason::FaultResume { reason } => write!(
                f,
                "resuming after {} needs a person, in every approval mode",
                pause_text(*reason)
            ),
            Reason::UnconfirmedSetupValue { key } => write!(
                f,
                "{key} was set by an agent and no person has confirmed it; a person confirms it on the printer's page, or approves this start"
            ),
            Reason::InvalidSetting { detail, .. } => write!(f, "{detail}"),
        }
    }
}
