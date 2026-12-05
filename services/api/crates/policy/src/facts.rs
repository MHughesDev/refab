//! The inputs of a decision: who asks, about which printer of this install,
//! and when. The API gathers them; the policy only reads them.

use refab_config::{AgentAccess, AgentGrant, ClockTime, LocalPrinterSettings, ResolvedPrinter};
use refab_protocol::events::PrinterState;
use refab_protocol::{PrinterId, Timestamp, UserId};

use crate::action::Action;

/// How a person reaches the server (safety policy, "Phone pairing and agent
/// credentials").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Via {
    /// The tray app on the PC, with the tray's own credential.
    Tray,
    /// A paired phone, with its device credential.
    Phone {
        /// The phone was removed in the tray: its credential no longer
        /// counts, and it is refused at check 1.
        removed: bool,
    },
}

/// Who is asking, as the API authenticated them. There are no accounts
/// (ADR-0028): a person is someone at the PC using the tray, or someone
/// holding a paired phone; an agent acts under a grant created in the tray.
#[derive(Clone, Debug, PartialEq)]
pub enum Actor {
    /// No valid credential: not the tray, not a paired phone, not an agent
    /// grant token.
    Unauthenticated,
    /// A person, through human-only UI in the tray or the app on a paired
    /// phone.
    Person {
        /// The person's ID: the tray's fixed `usr_…`, or the phone's own,
        /// given at pairing. It is the `by_user` of approvals and tokens.
        user: UserId,
        /// The tray or a paired phone.
        via: Via,
    },
    /// An agent acting under its grant: the Refab Assistant, or an outside
    /// MCP agent on the PC. The policy treats them all the same (ADR-0021).
    Agent(AgentGrant),
}

impl Actor {
    /// A person at the PC, in the tray.
    pub fn tray(user: UserId) -> Self {
        Actor::Person {
            user,
            via: Via::Tray,
        }
    }

    /// A person on a paired phone that has not been removed.
    pub fn phone(user: UserId) -> Self {
        Actor::Person {
            user,
            via: Via::Phone { removed: false },
        }
    }

    /// The same actor as `refab-config` sees it, for settings changes: a
    /// person (tray or phone) is a `user`.
    pub(crate) fn config_actor(&self) -> Option<refab_config::Actor> {
        match self {
            Actor::Unauthenticated => None,
            Actor::Person { user, .. } => Some(refab_config::Actor::User(user.clone())),
            Actor::Agent(grant) => Some(refab_config::Actor::Agent(grant.agent_id.clone())),
        }
    }
}

/// Install state the policy needs. There is one install and one data set
/// (ADR-0028), so nothing here names an account.
#[derive(Clone, Debug, PartialEq)]
pub struct InstallFacts {
    /// The kill switch is engaged: every agent grant keeps only `view`.
    pub kill_switch: bool,
    /// The install's one agent access level, `agents.access` (ADR-0059):
    /// the scopes of every agent.
    pub agent_access: AgentAccess,
    /// The UTC offset of the install's time zone at `now`, in seconds,
    /// worked out by the caller from `time_zone`. `None` while the time zone
    /// is not known; offsets over 18 h are treated as unknown.
    pub utc_offset_s: Option<i32>,
}

impl InstallFacts {
    /// The local time of day at `now` in the install's time zone.
    pub fn local_time(&self, now: Timestamp) -> Option<ClockTime> {
        let offset = self.utc_offset_s?;
        if offset.unsigned_abs() > 18 * 3600 {
            return None;
        }
        let secs = (now.unix_seconds() + i64::from(offset)).rem_euclid(86_400);
        ClockTime::new((secs / 3600) as u16, (secs % 3600 / 60) as u16)
    }
}

/// A printer of this install as the server knows it at `now`.
#[derive(Clone, Copy, Debug)]
pub struct PrinterFacts<'a> {
    /// The printer.
    pub printer_id: &'a PrinterId,
    /// Its resolved settings.
    pub settings: &'a ResolvedPrinter,
    /// Its bridge-local settings, as last reported (read-only in the server).
    pub local: &'a LocalPrinterSettings,
    /// Its state, as last reported by the bridge.
    pub state: &'a PrinterState,
    /// Jobs started on it under a `standing` approval in the last 24 hours
    /// (counted when the bridge acked their `job.start` `accepted`; M2,
    /// ADR-0047).
    pub standing_starts_24h: u32,
}

/// The printer a request is about, as the API looked it up on this install.
#[derive(Clone, Copy, Debug)]
pub enum PrinterRef<'a> {
    /// The request names no printer.
    NotNamed,
    /// The request names a printer this install does not have.
    NotOnInstall(&'a PrinterId),
    /// A printer of this install.
    OnInstall(PrinterFacts<'a>),
}

impl PrinterRef<'_> {
    /// The printer's ID, if the request names one.
    pub fn id(&self) -> Option<&PrinterId> {
        match self {
            PrinterRef::NotNamed => None,
            PrinterRef::NotOnInstall(id) => Some(id),
            PrinterRef::OnInstall(p) => Some(p.printer_id),
        }
    }
}

/// One request to decide.
#[derive(Clone, Copy, Debug)]
pub struct Request<'a> {
    /// Who asks.
    pub actor: &'a Actor,
    /// The install.
    pub install: &'a InstallFacts,
    /// The printer, if the action names one.
    pub printer: PrinterRef<'a>,
    /// What they ask to do.
    pub action: &'a Action,
    /// Now (the policy reads no clock).
    pub now: Timestamp,
}

/// A printer state's name, as the protocol writes it.
pub(crate) fn state_name(s: &PrinterState) -> &'static str {
    match s {
        PrinterState::Offline => "offline",
        PrinterState::Idle => "idle",
        PrinterState::Preparing => "preparing",
        PrinterState::Printing => "printing",
        PrinterState::Paused { .. } => "paused",
        PrinterState::Finishing => "finishing",
        PrinterState::Error { .. } => "in an error state",
        PrinterState::Busy => "busy",
    }
}
