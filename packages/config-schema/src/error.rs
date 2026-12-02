//! Why a settings change or a stored layer was refused.

use std::fmt;

use crate::owner::Scope;

/// The reason a write was refused.
#[derive(Clone, Debug, PartialEq)]
pub enum RefusalReason {
    /// No such field.
    UnknownField,
    /// The field cannot be set in this layer (e.g. a safety field in a job).
    NotSettableHere {
        /// The layer it was written to.
        scope: Scope,
    },
    /// The actor may not write a field with this owner. For an agent this is
    /// `settings_change_refused`: only the user changes it.
    OwnerOnly {
        /// The field's owner.
        owner: &'static str,
        /// The actor that tried.
        actor: &'static str,
    },
    /// A `local` field: set only in the tray on the PC, never in a server layer
    /// and never by `config.sync`.
    LocalOnly,
    /// The value has the wrong type or is out of range.
    InvalidValue(String),
    /// An agent's value is outside the user's range for it.
    OutsideAgentBounds {
        /// Lowest value the agent may write.
        min: f64,
        /// Highest value the agent may write.
        max: f64,
    },
    /// A temperature above the cap that applies to it.
    OverTempCap {
        /// The value, °C.
        value_c: u16,
        /// The cap, °C.
        cap_c: u16,
    },
    /// A duration above `safety.max_job_duration_s`.
    OverMaxDuration {
        /// The value, s.
        value_s: u32,
        /// The maximum, s.
        max_s: u32,
    },
    /// Turning auto-approve on needs the standing bed-clear acknowledgment
    /// in the same change.
    AckRequired,
    /// The acknowledgment does not name this user, this printer and now, or
    /// was written without turning auto-approve on.
    AckMismatch(&'static str),
}

/// A refused write: the field key and why.
#[derive(Clone, Debug, PartialEq)]
pub struct Refusal {
    /// The field key (or the layer key that was refused).
    pub key: String,
    /// Why.
    pub reason: RefusalReason,
}

impl Refusal {
    /// Build a refusal.
    pub fn new(key: impl Into<String>, reason: RefusalReason) -> Self {
        Refusal {
            key: key.into(),
            reason,
        }
    }

    /// The machine-readable code. `settings_change_refused` (mcp-tools spec)
    /// is what an agent gets for any field only the user (or only the
    /// bridge) may change.
    pub fn code(&self) -> &'static str {
        match self.reason {
            RefusalReason::OwnerOnly { .. } | RefusalReason::LocalOnly => "settings_change_refused",
            RefusalReason::UnknownField | RefusalReason::NotSettableHere { .. } => "not_settable",
            RefusalReason::InvalidValue(_) => "invalid_value",
            RefusalReason::OutsideAgentBounds { .. } => "outside_agent_bounds",
            RefusalReason::OverTempCap { .. } | RefusalReason::OverMaxDuration { .. } => "over_cap",
            RefusalReason::AckRequired | RefusalReason::AckMismatch(_) => "bed_clear_ack_required",
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({}): ", self.key, self.code())?;
        match &self.reason {
            RefusalReason::UnknownField => write!(f, "no such field"),
            RefusalReason::NotSettableHere { scope } => {
                write!(f, "cannot be set in the {scope:?} layer")
            }
            RefusalReason::OwnerOnly { owner, actor } => {
                write!(f, "owner is {owner}; a {actor} cannot change it")
            }
            RefusalReason::LocalOnly => {
                write!(f, "set only in the bridge tray on that PC")
            }
            RefusalReason::InvalidValue(detail) => write!(f, "{detail}"),
            RefusalReason::OutsideAgentBounds { min, max } => {
                write!(f, "an agent may only write values from {min} to {max}")
            }
            RefusalReason::OverTempCap { value_c, cap_c } => {
                write!(f, "{value_c} °C is over the {cap_c} °C cap")
            }
            RefusalReason::OverMaxDuration { value_s, max_s } => {
                write!(f, "{value_s} s is over the {max_s} s maximum")
            }
            RefusalReason::AckRequired => write!(
                f,
                "turning auto-approve on needs the standing bed-clear acknowledgment"
            ),
            RefusalReason::AckMismatch(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for Refusal {}
