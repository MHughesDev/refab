//! Settings and grant changes through the policy (safety policy,
//! "Human-only actions" and "Agent-specific protections"; configuration,
//! "Agent grants"; ADR-0010).
//!
//! Ownership is `refab-config`'s rule, not re-implemented here. An agent
//! that asks to change a user-owned field gets `settings_change_refused`
//! with a link the user can open. No agent, the Refab Assistant included, changes a safety
//! setting, the approval mode or its limits, a grant or a scope.

use std::fmt;

use refab_config::Scope;
use refab_protocol::{AgentId, PrinterId};

/// Where the user can make a change an agent was refused: a path on
/// refab.ai (and the same screen in the app), relative to the site's root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsLink {
    /// The settings layer of the field.
    pub scope: Scope,
    /// The printer, for a printer field.
    pub printer: Option<PrinterId>,
    /// The agent grant, for a grant field.
    pub agent: Option<AgentId>,
    /// The field key.
    pub key: String,
}

impl SettingsLink {
    /// The path, e.g. `settings/printers/prn_…?field=approval_mode`.
    pub fn path(&self) -> String {
        let page = match (&self.printer, &self.agent) {
            (Some(p), _) => format!("settings/printers/{p}"),
            (None, Some(a)) => format!("settings/agents/{a}"),
            (None, None) => format!("settings/{}", scope_name(self.scope)),
        };
        format!("{page}?field={}", self.key)
    }
}

impl fmt::Display for SettingsLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.path())
    }
}

fn scope_name(s: Scope) -> &'static str {
    match s {
        Scope::Account => "account",
        Scope::Location => "location",
        Scope::Bridge => "bridge",
        Scope::Printer => "printers",
        Scope::Job => "jobs",
    }
}
