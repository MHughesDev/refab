//! Agent grants and the one agent access level (configuration spec, "Agent
//! grants"; mcp-tools spec, "Scopes"; ADR-0059). A grant is an agent's
//! identity only; what every agent may do is the install's access level,
//! `agents.access`. Every grant field and the level are user-owned: no
//! agent, the Refab Assistant included, changes any of them, not even on its
//! own grant.

use refab_protocol::AgentId;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{Refusal, RefusalReason};
use crate::owner::{Actor, Owner};

/// A scope a tool needs. There is no raw G-code scope (ADR-0059): no tool
/// sends raw G-code.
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
}

/// The install's one agent access level, `agents.access` (ADR-0059): the
/// only access choice a person makes, for every agent alike. Human-only:
/// changed by a person in the tray or on a paired phone, never by an agent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AgentAccess {
    /// Look, design, slice and queue: `view, design, prepare`.
    Limited,
    /// Also ask to print and control printers: `view, design, prepare,
    /// print, control`. Every print still goes through the approvals.
    #[default]
    Full,
}

impl AgentAccess {
    /// The scopes the level gives, before revocation and the kill switch.
    pub fn scopes(self) -> &'static [GrantScope] {
        match self {
            AgentAccess::Limited => &[GrantScope::View, GrantScope::Design, GrantScope::Prepare],
            AgentAccess::Full => &[
                GrantScope::View,
                GrantScope::Design,
                GrantScope::Prepare,
                GrantScope::Print,
                GrantScope::Control,
            ],
        }
    }

    /// Does the level give `scope` (before the kill switch)?
    pub fn allows(self, scope: GrantScope) -> bool {
        self.scopes().contains(&scope)
    }

    /// `limited` or `full`.
    pub fn name(self) -> &'static str {
        match self {
            AgentAccess::Limited => "limited",
            AgentAccess::Full => "full",
        }
    }

    /// Parse `limited` or `full`.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "limited" => Some(AgentAccess::Limited),
            "full" => Some(AgentAccess::Full),
            _ => None,
        }
    }

    /// Set the level to `to`. Only a person may; an agent, the Refab
    /// Assistant included, gets `settings_change_refused`.
    pub fn change(to: AgentAccess, actor: &Actor) -> Result<AgentAccess, Refusal> {
        if !actor.may_write(GRANT_FIELD_OWNER) {
            return Err(Refusal::new(
                ACCESS_KEY,
                RefusalReason::OwnerOnly {
                    owner: GRANT_FIELD_OWNER.name(),
                    actor: actor.kind(),
                },
            ));
        }
        Ok(to)
    }
}

/// The access level's key (`configuration.md`, "Agent grants").
pub const ACCESS_KEY: &str = "agents.access";

/// The scopes in effect for an agent (ADR-0059): none if its grant is
/// revoked, `view` only while the kill switch holds it (its grant suspended,
/// or the switch engaged), else the level's.
pub fn effective_scopes(level: AgentAccess, revoked: bool, kill_switch: bool) -> Vec<GrantScope> {
    if revoked {
        Vec::new()
    } else if kill_switch {
        vec![GrantScope::View]
    } else {
        level.scopes().to_vec()
    }
}

/// One agent's grant on this install: its identity only. Created and
/// revoked only in the tray on the PC; its token is a secret, never a field.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AgentGrant {
    /// The agent (`agt_…`).
    pub agent_id: AgentId,
    /// Name shown to the user.
    pub name: String,
    /// Revoked: no scope at all.
    pub revoked: bool,
    /// Suspended by the kill switch: `view` only.
    pub suspended: bool,
}

/// The grant fields an actor might try to change. All are owned `user`.
pub const GRANT_FIELDS: &[&str] = &["name", "revoked", "suspended"];

/// Fields older apps sent with a grant (ADR-0059): ignored, never stored.
pub const IGNORED_GRANT_FIELDS: &[&str] = &["scopes", "printers"];

/// Owner of every grant field, and of the access level.
pub const GRANT_FIELD_OWNER: Owner = Owner::User;

impl AgentGrant {
    /// A new grant named `name`, not revoked or suspended.
    pub fn new(agent_id: AgentId, name: impl Into<String>) -> Self {
        AgentGrant {
            agent_id,
            name: name.into(),
            revoked: false,
            suspended: false,
        }
    }

    /// The Refab Assistant's grant, created at install.
    pub fn refab_assistant(agent_id: AgentId) -> Self {
        AgentGrant::new(agent_id, "Refab Assistant")
    }

    /// The scopes in effect under `level`: none if revoked, `view` only if
    /// suspended.
    pub fn effective_scopes(&self, level: AgentAccess) -> Vec<GrantScope> {
        effective_scopes(level, self.revoked, self.suspended)
    }

    /// Change one field. Only a person may; an agent gets
    /// `settings_change_refused` and the grant is unchanged. `scopes` and
    /// `printers` from an older app change nothing ([`IGNORED_GRANT_FIELDS`]).
    pub fn change(&self, key: &str, value: Value, actor: &Actor) -> Result<AgentGrant, Refusal> {
        if !GRANT_FIELDS.contains(&key) && !IGNORED_GRANT_FIELDS.contains(&key) {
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
        if IGNORED_GRANT_FIELDS.contains(&key) {
            return Ok(self.clone());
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
