//! The inputs of a decision: who asks, about which account and printer, and
//! when. The API gathers them; the policy only reads them.

use refab_config::{AgentGrant, ClockTime, LocalPrinterSettings, ResolvedPrinter};
use refab_protocol::events::PrinterState;
use refab_protocol::{AccountId, PrinterId, Timestamp, UserId};

use crate::action::Action;

/// Who is asking, as the API authenticated them.
#[derive(Clone, Debug, PartialEq)]
pub enum Actor {
    /// No valid session and no valid agent credential.
    Unauthenticated,
    /// A person, through human-only UI in the app or on refab.ai.
    User {
        /// The user.
        user: UserId,
        /// The account they are signed in to.
        account: AccountId,
    },
    /// An agent acting under its grant: the Refab Assistant, or an outside
    /// MCP client. The policy treats them all the same (ADR-0021).
    Agent {
        /// The account the grant belongs to.
        account: AccountId,
        /// The grant, as stored now.
        grant: AgentGrant,
    },
}

impl Actor {
    /// The account the actor acts in, if authenticated.
    pub fn account(&self) -> Option<&AccountId> {
        match self {
            Actor::Unauthenticated => None,
            Actor::User { account, .. } | Actor::Agent { account, .. } => Some(account),
        }
    }

    /// The same actor as `refab-config` sees it, for settings changes.
    pub(crate) fn config_actor(&self) -> Option<refab_config::Actor> {
        match self {
            Actor::Unauthenticated => None,
            Actor::User { user, .. } => Some(refab_config::Actor::User(user.clone())),
            Actor::Agent { grant, .. } => Some(refab_config::Actor::Agent(grant.agent_id.clone())),
        }
    }
}

/// Account state the policy needs.
#[derive(Clone, Debug, PartialEq)]
pub struct AccountFacts {
    /// The account.
    pub account_id: AccountId,
    /// The kill switch is engaged: every agent grant keeps only `view`.
    pub kill_switch: bool,
    /// The UTC offset of the account's time zone at `now`, in seconds,
    /// worked out by the caller from `time_zone`. `None` while the time zone
    /// is not set; offsets over 18 h are treated as unknown.
    pub utc_offset_s: Option<i32>,
}

impl AccountFacts {
    /// The local time of day at `now` in the account's time zone.
    pub fn local_time(&self, now: Timestamp) -> Option<ClockTime> {
        let offset = self.utc_offset_s?;
        if offset.unsigned_abs() > 18 * 3600 {
            return None;
        }
        let secs = (now.unix_seconds() + i64::from(offset)).rem_euclid(86_400);
        ClockTime::new((secs / 3600) as u16, (secs % 3600 / 60) as u16)
    }
}

/// A printer as the cloud knows it at `now`.
#[derive(Clone, Copy, Debug)]
pub struct PrinterFacts<'a> {
    /// The printer.
    pub printer_id: &'a PrinterId,
    /// The account it belongs to.
    pub account_id: &'a AccountId,
    /// Its resolved settings.
    pub settings: &'a ResolvedPrinter,
    /// Its bridge-local settings, as last reported (read-only in the cloud).
    pub local: &'a LocalPrinterSettings,
    /// Its state, as last reported by the bridge.
    pub state: &'a PrinterState,
}

/// One request to decide.
#[derive(Clone, Copy, Debug)]
pub struct Request<'a> {
    /// Who asks.
    pub actor: &'a Actor,
    /// The account.
    pub account: &'a AccountFacts,
    /// The printer, if the action is about one.
    pub printer: Option<PrinterFacts<'a>>,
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
