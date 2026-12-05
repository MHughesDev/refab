//! The outcome of a decision and its record for the activity log
//! (safety policy, "Server policy (layer 1)": every outcome is logged).

use std::fmt;

use refab_config::BedClearAck;
use refab_protocol::{AgentId, AutoApproveLimits, JobId, PrinterId, Timestamp, UserId};

use crate::action::Action;
use crate::facts::{Actor, Request, Via};
use crate::reason::Reason;

/// The checks, in the order the spec runs them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Check {
    /// 1. A person (the tray, or a paired phone not removed) or an agent
    ///    grant not revoked.
    Actor,
    /// 2. The grant's scopes, not suspended by the kill switch; human-only
    ///    actions and settings for people only, tray-only ones for the tray.
    Scopes,
    /// 3. The printer exists on this install and is in the grant's
    ///    allow-list.
    AllowList,
    /// 4. The printer is enabled, in a state for the action, and the
    ///    schedule and quiet hours allow a start now.
    Schedule,
    /// 5. The action and the job fit the printer and its caps.
    Fit,
    /// 6. The approval mode: who approves a start or a fault resume.
    ApprovalMode,
}

impl Check {
    /// Every check, in order.
    pub const ALL: [Check; 6] = [
        Check::Actor,
        Check::Scopes,
        Check::AllowList,
        Check::Schedule,
        Check::Fit,
        Check::ApprovalMode,
    ];

    /// A short name for the activity log.
    pub fn name(self) -> &'static str {
        match self {
            Check::Actor => "actor",
            Check::Scopes => "scopes",
            Check::AllowList => "allow_list",
            Check::Schedule => "schedule",
            Check::Fit => "fit",
            Check::ApprovalMode => "approval_mode",
        }
    }
}

/// Why an allowed action may go ahead.
#[derive(Clone, Debug, PartialEq)]
pub enum Grounds {
    /// The actor's scopes allow it; no approval is involved.
    Permitted,
    /// A person approved it (a start, or a resume after a fault): the API
    /// mints a `human` token.
    Person {
        /// The person (the tray's ID or the phone's).
        by_user: UserId,
        /// When they approved.
        at: Timestamp,
        /// A start on a printer that requires bed-clear: a person confirms
        /// it in the app or the tray before the token is minted (ADR-0015).
        confirm_bed_clear: bool,
    },
    /// The printer's auto-approve policy (ADR-0023): the API mints a
    /// `standing` token from the acknowledgment and these limits.
    Standing {
        /// The standing bed-clear acknowledgment.
        ack: BedClearAck,
        /// The limits that applied, for the token.
        limits: AutoApproveLimits,
    },
}

/// Allow, ask a person, or refuse.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// Go ahead.
    Allow(Grounds),
    /// A person must approve; the reason names the limit.
    NeedsHuman(Reason),
    /// No.
    Refuse(Reason),
}

/// A decision: the outcome and the check that decided it (for an allow, the
/// last check that ran).
#[derive(Clone, Debug, PartialEq)]
pub struct Decision {
    /// The outcome.
    pub outcome: Outcome,
    /// The check that decided it.
    pub check: Check,
}

impl Decision {
    pub(crate) fn allow(check: Check, grounds: Grounds) -> Self {
        Decision {
            outcome: Outcome::Allow(grounds),
            check,
        }
    }

    pub(crate) fn needs_human(check: Check, reason: Reason) -> Self {
        Decision {
            outcome: Outcome::NeedsHuman(reason),
            check,
        }
    }

    pub(crate) fn refuse(check: Check, reason: Reason) -> Self {
        Decision {
            outcome: Outcome::Refuse(reason),
            check,
        }
    }

    /// Allowed?
    pub fn is_allow(&self) -> bool {
        matches!(self.outcome, Outcome::Allow(_))
    }

    /// Needs a person?
    pub fn is_needs_human(&self) -> bool {
        matches!(self.outcome, Outcome::NeedsHuman(_))
    }

    /// Refused?
    pub fn is_refuse(&self) -> bool {
        matches!(self.outcome, Outcome::Refuse(_))
    }

    /// The reason, unless allowed.
    pub fn reason(&self) -> Option<&Reason> {
        match &self.outcome {
            Outcome::Allow(_) => None,
            Outcome::NeedsHuman(r) | Outcome::Refuse(r) => Some(r),
        }
    }

    /// The grounds, if allowed.
    pub fn grounds(&self) -> Option<&Grounds> {
        match &self.outcome {
            Outcome::Allow(g) => Some(g),
            _ => None,
        }
    }

    /// `allow`, `needs_human` or `refuse`.
    pub fn kind(&self) -> &'static str {
        match self.outcome {
            Outcome::Allow(_) => "allow",
            Outcome::NeedsHuman(_) => "needs_human",
            Outcome::Refuse(_) => "refuse",
        }
    }

    /// The activity-log record of this decision for `req`.
    pub fn record(&self, req: &Request<'_>) -> DecisionRecord {
        DecisionRecord {
            at: req.now,
            actor: ActorRef::of(req.actor),
            action: req.action.name(),
            printer: req.printer.id().cloned(),
            job: match req.action {
                Action::Start(s) => Some(s.job.job_id.clone()),
                _ => None,
            },
            outcome: self.kind(),
            check: self.check.name(),
            code: self.reason().map(Reason::code),
            limit: self.reason().and_then(|r| r.limit().map(str::to_owned)),
            reason: self.reason().map(ToString::to_string),
        }
    }
}

/// Who acted, for the log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActorRef {
    /// No valid credential.
    Unauthenticated,
    /// A person, in the tray or on a paired phone.
    Person {
        /// The person's ID.
        user: UserId,
        /// The tray or a phone.
        via: Via,
    },
    /// An agent grant.
    Agent(AgentId),
}

impl ActorRef {
    /// The log form of an actor.
    pub fn of(actor: &Actor) -> Self {
        match actor {
            Actor::Unauthenticated => ActorRef::Unauthenticated,
            Actor::Person { user, via } => ActorRef::Person {
                user: user.clone(),
                via: *via,
            },
            Actor::Agent(grant) => ActorRef::Agent(grant.agent_id.clone()),
        }
    }
}

impl fmt::Display for ActorRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ActorRef::Unauthenticated => write!(f, "unauthenticated"),
            ActorRef::Person {
                user,
                via: Via::Tray,
            } => write!(f, "{user} (tray)"),
            ActorRef::Person {
                user,
                via: Via::Phone { .. },
            } => write!(f, "{user} (phone)"),
            ActorRef::Agent(a) => write!(f, "{a}"),
        }
    }
}

/// One line of the activity log: actor, action, printer and result
/// (safety policy, "Agent-specific protections"). It holds no secret: the
/// policy never sees one.
#[derive(Clone, Debug, PartialEq)]
pub struct DecisionRecord {
    /// When.
    pub at: Timestamp,
    /// Who.
    pub actor: ActorRef,
    /// What, e.g. `start`.
    pub action: &'static str,
    /// Which printer.
    pub printer: Option<PrinterId>,
    /// Which job.
    pub job: Option<JobId>,
    /// `allow`, `needs_human` or `refuse`.
    pub outcome: &'static str,
    /// The check that decided it.
    pub check: &'static str,
    /// The reason's code.
    pub code: Option<&'static str>,
    /// The setting or limit involved.
    pub limit: Option<String>,
    /// The reason, as a sentence.
    pub reason: Option<String>,
}
