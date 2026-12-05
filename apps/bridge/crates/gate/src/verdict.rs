//! What the gate decided about a command, and which rule decided it.

use std::fmt;

use refab_protocol::{Ack, AckStatus, MessageId, RejectReason};

/// The ten gate rules (safety policy, "Bridge local gate (layer 2)"), in the
/// order the gate runs them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Rule {
    /// 1. Not expired; lifetime at most 600 s.
    Expiry,
    /// 2. The ID has not been seen.
    Dedupe,
    /// 3. Clock offset known and within 30 s.
    Clock,
    /// 4. Settings synced.
    SyncedSettings,
    /// 5. In the printer's allowed command set.
    AllowedSet,
    /// 6. Approval token valid.
    Token,
    /// 7. Bed-clear and auto-approve.
    BedClear,
    /// 8. Printer state and fault resume.
    PrinterState,
    /// 9. Temperature caps.
    TempCaps,
    /// 10. G-code scan.
    GcodeScan,
}

impl Rule {
    /// Every rule, in order.
    pub const ALL: [Rule; 10] = [
        Rule::Expiry,
        Rule::Dedupe,
        Rule::Clock,
        Rule::SyncedSettings,
        Rule::AllowedSet,
        Rule::Token,
        Rule::BedClear,
        Rule::PrinterState,
        Rule::TempCaps,
        Rule::GcodeScan,
    ];

    /// The rule's number in the spec (1 to 10).
    pub fn number(self) -> u8 {
        self as u8 + 1
    }
}

/// The gate's answer to one command. Its `detail` never holds a secret or a
/// token signature.
#[derive(Clone, Debug, PartialEq)]
pub struct Verdict {
    status: AckStatus,
    rule: Option<Rule>,
    detail: Option<String>,
}

impl Verdict {
    /// Passed every rule.
    pub(crate) fn accepted() -> Self {
        Verdict {
            status: AckStatus::Accepted,
            rule: None,
            detail: None,
        }
    }

    /// Expired (rule 1).
    pub(crate) fn expired(detail: impl Into<String>) -> Self {
        Verdict {
            status: AckStatus::Expired,
            rule: Some(Rule::Expiry),
            detail: Some(detail.into()),
        }
    }

    /// Seen before, or the store cannot prove it is new (rule 2).
    pub(crate) fn duplicate(detail: impl Into<String>) -> Self {
        Verdict {
            status: AckStatus::Duplicate,
            rule: Some(Rule::Dedupe),
            detail: Some(detail.into()),
        }
    }

    /// Rejected by `rule` with `reason`.
    pub(crate) fn rejected(rule: Rule, reason: RejectReason, detail: impl Into<String>) -> Self {
        Verdict {
            status: AckStatus::Rejected { reason },
            rule: Some(rule),
            detail: Some(detail.into()),
        }
    }

    /// A command that did not parse.
    pub(crate) fn malformed() -> Self {
        Verdict {
            status: AckStatus::Rejected {
                reason: RejectReason::Malformed,
            },
            rule: None,
            detail: Some("the command did not parse".into()),
        }
    }

    /// The ack status.
    pub fn status(&self) -> AckStatus {
        self.status
    }

    /// `true` when the command may run.
    pub fn is_accepted(&self) -> bool {
        self.status == AckStatus::Accepted
    }

    /// The reject reason, for `rejected`.
    pub fn reason(&self) -> Option<RejectReason> {
        match self.status {
            AckStatus::Rejected { reason } => Some(reason),
            _ => None,
        }
    }

    /// The rule that decided, when one did (`None` for accepted and malformed).
    pub fn rule(&self) -> Option<Rule> {
        self.rule
    }

    /// Human-readable detail.
    pub fn detail(&self) -> Option<&str> {
        self.detail.as_deref()
    }

    /// The `ack` to send for `command_id`.
    pub fn to_ack(&self, command_id: MessageId) -> Ack {
        Ack {
            command_id,
            status: self.status,
            detail: self.detail.clone(),
        }
    }
}

impl fmt::Display for Verdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.status {
            AckStatus::Accepted => f.write_str("accepted")?,
            AckStatus::Expired => f.write_str("expired")?,
            AckStatus::Duplicate => f.write_str("duplicate")?,
            AckStatus::Rejected { reason } => write!(f, "rejected ({reason:?})")?,
        }
        if let Some(rule) = self.rule {
            write!(f, " by rule {}", rule.number())?;
        }
        if let Some(detail) = &self.detail {
            write!(f, ": {detail}")?;
        }
        Ok(())
    }
}
