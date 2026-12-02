//! Agent grants (configuration spec, "Agent grants"; mcp-tools spec,
//! "Scopes"). Every grant field is user-owned: no agent, the Refab Assistant
//! included, changes any of them, not even on its own grant.

use refab_protocol::{AgentId, PrinterId};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{Refusal, RefusalReason};
use crate::owner::{Actor, Owner};

/// A scope an agent grant can hold.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum GrantScope {
    /// Read status, jobs, settings.
    View,
    /// Designs and uploads.
    Design,
    /// Slice, queue, calibrate, discover.
    Prepare,
    /// Ask to start a job.
    Print,
    /// Pause, resume, cancel, heat, home.
    Control,
    /// Raw G-code (off by default).
    RawGcode,
}

/// One agent's grant on the account.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AgentGrant {
    /// The agent (`agt_…`).
    pub agent_id: AgentId,
    /// Name shown to the user.
    pub name: String,
    /// Granted scopes.
    pub scopes: Vec<GrantScope>,
    /// Printer allow-list; `null` = every printer of the account.
    pub printers: Option<Vec<PrinterId>>,
    /// Monthly credit cap; `null` = the plan's limit.
    pub monthly_credit_cap: Option<u32>,
    /// Revoked: no scope at all.
    pub revoked: bool,
    /// Suspended by the kill switch: `view` only.
    pub suspended: bool,
}

/// The grant fields an actor might try to change. All are owned `user`.
pub const GRANT_FIELDS: &[&str] = &[
    "name",
    "scopes",
    "printers",
    "monthly_credit_cap",
    "revoked",
    "suspended",
];

/// Owner of every grant field.
pub const GRANT_FIELD_OWNER: Owner = Owner::User;

impl AgentGrant {
    /// The Refab Assistant's grant, created at sign-up with the default
    /// scopes `view, design, prepare, print, control`.
    pub fn refab_assistant(agent_id: AgentId) -> Self {
        AgentGrant {
            agent_id,
            name: "Refab Assistant".into(),
            scopes: vec![
                GrantScope::View,
                GrantScope::Design,
                GrantScope::Prepare,
                GrantScope::Print,
                GrantScope::Control,
            ],
            printers: None,
            monthly_credit_cap: None,
            revoked: false,
            suspended: false,
        }
    }

    /// The scopes in effect: none if revoked, `view` only if suspended.
    pub fn effective_scopes(&self) -> Vec<GrantScope> {
        if self.revoked {
            Vec::new()
        } else if self.suspended {
            self.scopes
                .iter()
                .copied()
                .filter(|s| *s == GrantScope::View)
                .collect()
        } else {
            self.scopes.clone()
        }
    }

    /// Does the grant reach this printer?
    pub fn allows_printer(&self, printer: &PrinterId) -> bool {
        self.printers.as_ref().is_none_or(|p| p.contains(printer))
    }

    /// Change one field. Only a person may; an agent gets
    /// `settings_change_refused` and the grant is unchanged.
    pub fn change(&self, key: &str, value: Value, actor: &Actor) -> Result<AgentGrant, Refusal> {
        if !GRANT_FIELDS.contains(&key) {
            return Err(Refusal::new(key, RefusalReason::UnknownField));
        }
        if !actor.may_write(GRANT_FIELD_OWNER) {
            return Err(Refusal::new(
                key,
                RefusalReason::OwnerOnly {
                    owner: GRANT_FIELD_OWNER.name(),
                    actor: actor.kind(),
                },
            ));
        }
        let mut json = serde_json::to_value(self).expect("a grant serializes");
        json[key] = value;
        let grant: AgentGrant = serde_json::from_value(json)
            .map_err(|e| Refusal::new(key, RefusalReason::InvalidValue(e.to_string())))?;
        let name_len = grant.name.chars().count();
        if !(1..=64).contains(&name_len) {
            return Err(Refusal::new(
                "name",
                RefusalReason::InvalidValue("expected 1 to 64 characters".into()),
            ));
        }
        Ok(grant)
    }
}
