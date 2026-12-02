//! Settings and grant changes through the policy (safety policy,
//! "Human-only actions" and "Agent-specific protections"; configuration,
//! "Agent grants"; ADR-0010).
//!
//! Ownership is `refab-config`'s rule, not re-implemented here: the policy
//! calls [`refab_config::apply_change`] and [`AgentGrant::change`] and turns
//! an ownership refusal into `settings_change_refused` with a link the user
//! can open. No agent, the Refab Assistant included, changes a safety
//! setting, the approval mode or its limits, a grant or a scope.

use std::fmt;

use refab_config::{AgentGrant, Applied, GrantScope, LayerStack, Refusal, Scope, Write};
use refab_protocol::{AgentId, PrinterId, Timestamp};
use serde_json::Value;

use crate::decision::Check;
use crate::engine::{check_actor, require_scope};
use crate::facts::{AccountFacts, Actor};
use crate::reason::Reason;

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

/// The code `refab-config` gives an ownership refusal.
const SETTINGS_CHANGE_REFUSED: &str = "settings_change_refused";

fn invalid(r: &Refusal) -> Reason {
    Reason::InvalidSetting {
        key: r.key.clone(),
        code: r.code(),
        detail: r.to_string(),
    }
}

/// A settings change to decide.
#[derive(Clone, Copy, Debug)]
pub struct SettingsRequest<'a> {
    /// Who asks.
    pub actor: &'a Actor,
    /// The account.
    pub account: &'a AccountFacts,
    /// The account's layers as stored now.
    pub stack: &'a LayerStack,
    /// The layer to write.
    pub target: Scope,
    /// The writes.
    pub writes: &'a [Write],
    /// Now.
    pub now: Timestamp,
}

/// The outcome of a settings or grant change.
#[derive(Clone, Debug, PartialEq)]
pub struct ChangeDecision<T> {
    /// The change to store, or why not. Nothing is stored on a refusal.
    pub outcome: Result<T, Reason>,
    /// The check that decided it.
    pub check: Check,
}

impl<T> ChangeDecision<T> {
    fn refuse(check: Check, reason: Reason) -> Self {
        ChangeDecision {
            outcome: Err(reason),
            check,
        }
    }
}

/// Decide a settings change. A person may change what `refab-config` lets a
/// user change. An agent may change only `agent_bounded` fields, within their
/// bounds, with `prepare` in effect and the printer in its allow-list; any
/// other field gets `settings_change_refused` with a link, whatever the
/// agent's scopes.
pub fn decide_settings_change(req: &SettingsRequest<'_>) -> ChangeDecision<Applied> {
    if let Err(r) = check_actor(req.actor, req.account) {
        return ChangeDecision::refuse(Check::Actor, r);
    }
    let Some(actor) = req.actor.config_actor() else {
        return ChangeDecision::refuse(Check::Actor, Reason::Unauthenticated);
    };
    let printer = req
        .stack
        .layer(req.target)
        .and_then(|l| l.printer().cloned());
    let result = refab_config::apply_change(req.stack, req.target, &actor, req.now, req.writes);

    if let Err(r) = &result
        && r.code() == SETTINGS_CHANGE_REFUSED
    {
        return ChangeDecision::refuse(
            Check::Scopes,
            Reason::SettingsChangeRefused {
                key: r.key.clone(),
                link: SettingsLink {
                    scope: req.target,
                    printer,
                    agent: None,
                    key: r.key.clone(),
                },
            },
        );
    }
    if let Actor::Agent { grant, .. } = req.actor {
        if let Err(r) = require_scope(grant, req.account, GrantScope::Prepare) {
            return ChangeDecision::refuse(Check::Scopes, r);
        }
        if let Some(p) = &printer
            && !grant.allows_printer(p)
        {
            return ChangeDecision::refuse(
                Check::AllowList,
                Reason::PrinterNotAllowed { printer: p.clone() },
            );
        }
    }
    match result {
        Ok(applied) => ChangeDecision {
            outcome: Ok(applied),
            check: Check::Fit,
        },
        Err(r) => ChangeDecision::refuse(Check::Fit, invalid(&r)),
    }
}

/// Decide a change to one field of an agent grant (the caller has checked
/// the grant is on `account`). Every grant field is user-owned: an agent,
/// the Refab Assistant included, gets `settings_change_refused` with a link,
/// even for its own grant.
pub fn decide_grant_change(
    actor: &Actor,
    account: &AccountFacts,
    grant: &AgentGrant,
    key: &str,
    value: Value,
) -> ChangeDecision<AgentGrant> {
    if let Err(r) = check_actor(actor, account) {
        return ChangeDecision::refuse(Check::Actor, r);
    }
    let Some(config_actor) = actor.config_actor() else {
        return ChangeDecision::refuse(Check::Actor, Reason::Unauthenticated);
    };
    match grant.change(key, value, &config_actor) {
        Ok(g) => ChangeDecision {
            outcome: Ok(g),
            check: Check::Fit,
        },
        Err(r) if r.code() == SETTINGS_CHANGE_REFUSED => ChangeDecision::refuse(
            Check::Scopes,
            Reason::SettingsChangeRefused {
                key: r.key.clone(),
                link: SettingsLink {
                    scope: Scope::Account,
                    printer: None,
                    agent: Some(grant.agent_id.clone()),
                    key: r.key.clone(),
                },
            },
        ),
        Err(r) => ChangeDecision::refuse(Check::Fit, invalid(&r)),
    }
}
