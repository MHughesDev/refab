//! Calling the server policy (layer 1) for jobs: decide, and log the
//! decision (safety policy, "Agent-specific protections": every decision is
//! in the activity log with its actor, action, printer and result).

use refab_policy::{Action, Actor, Decision, InstallFacts, PrinterRef, Request};
use serde_json::json;

use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::state::AppState;

/// The activity actor for a policy actor.
pub(crate) fn activity_actor(actor: &Actor) -> ActorRef {
    match actor {
        Actor::Unauthenticated => ActorRef::system(),
        Actor::Person { user, .. } => ActorRef {
            kind: "person",
            id: Some(user.to_string()),
        },
        Actor::Agent(g) => ActorRef {
            kind: "agent",
            id: Some(g.agent_id.to_string()),
        },
    }
}

/// Decide `action` for `actor` now, and log the decision. Logging never
/// changes the outcome; a failure to log is reported.
pub(crate) async fn decide_and_log(
    app: &AppState,
    actor: &Actor,
    install: &InstallFacts,
    printer: PrinterRef<'_>,
    action: &Action,
) -> Decision {
    let req = Request {
        actor,
        install,
        printer,
        action,
        now: app.clock.now(),
    };
    let unconfirmed = unconfirmed_setup_keys(app, &printer).await;
    let keys: Vec<&str> = unconfirmed.iter().map(String::as_str).collect();
    let decision = refab_policy::decide_with_setup_marks(&req, &keys);
    let rec = decision.record(&req);
    let outcome = if decision.is_allow() {
        Outcome::Ok
    } else {
        Outcome::Refused
    };
    let mut entry = Entry::new(activity_actor(actor), "policy.decision", outcome).detail(json!({
        "action": rec.action,
        "outcome": rec.outcome,
        "check": rec.check,
        "code": rec.code,
        "limit": rec.limit,
        "reason": rec.reason,
    }));
    if let Some(p) = &rec.printer {
        entry = entry.printer(p);
    }
    if let Some(j) = &rec.job {
        entry = entry.subject(j.as_str());
    }
    if let Err(e) = activity::record_alone(&app.db, entry).await {
        tracing::error!(error = %e, "cannot log a policy decision");
    }
    decision
}

/// The policy-relied set-up keys (nozzle, loaded material) an agent set and
/// no person has confirmed (ADR-0037). If they cannot be read, every such key
/// counts as unconfirmed: a standing approval then needs a person (deny by
/// default).
async fn unconfirmed_setup_keys(app: &AppState, printer: &PrinterRef<'_>) -> Vec<String> {
    let Some(id) = printer.id() else {
        return Vec::new();
    };
    let all = || {
        refab_config::POLICY_RELIED_SETUP_KEYS
            .iter()
            .map(|k| (*k).to_owned())
            .collect::<Vec<_>>()
    };
    let mut tx = match app.db.read().await {
        Ok(tx) => tx,
        Err(e) => {
            tracing::error!(error = %e, "cannot read set-up marks; treating them as unconfirmed");
            return all();
        }
    };
    match crate::fleet::setup::unconfirmed_policy_keys(&mut tx, id).await {
        Ok(keys) => keys,
        Err(e) => {
            tracing::error!(error = ?e, "cannot read set-up marks; treating them as unconfirmed");
            all()
        }
    }
}
