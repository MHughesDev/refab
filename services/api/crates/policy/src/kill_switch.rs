//! The kill switch (safety policy, "Agent-specific protections"; ADR-0023):
//! what engaging it changes, worked out purely. The API stores the changes,
//! cancels and holds the jobs, sends `config.sync`, and records the install
//! as engaged, after which [`crate::decide`] keeps every agent to `view`.

use refab_config::{
    APPROVAL_MODE_KEY, AgentGrant, Applied, ApprovalMode, BED_CLEAR_ACK_KEY, Layer, LayerStack,
    Scope, Write,
};
use refab_protocol::{JobId, Timestamp};
use serde_json::Value;

use crate::action::HumanOnlyAction;
use crate::engine::check_actor;
use crate::facts::Actor;
use crate::reason::Reason;

/// What the kill switch applies to.
#[derive(Clone, Copy, Debug)]
pub struct KillSwitchRequest<'a> {
    /// Who pressed it: only a person may, in the app or the tray.
    pub actor: &'a Actor,
    /// Now.
    pub now: Timestamp,
    /// Every printer's settings stack on the install.
    pub printers: &'a [LayerStack],
    /// Every running job (delivered to or on a printer).
    pub running_jobs: &'a [JobId],
    /// Every job waiting in the queue.
    pub queued_jobs: &'a [JobId],
    /// Every agent grant on the install, the Refab Assistant's included.
    pub grants: &'a [AgentGrant],
}

/// The four things the kill switch does.
#[derive(Clone, Debug, PartialEq)]
pub struct KillSwitchPlan {
    /// Cancel every running job.
    pub cancel: Vec<JobId>,
    /// Hold every queued job until a person releases the queue.
    pub hold: Vec<JobId>,
    /// Auto-approve off on every printer that had it, with the standing
    /// acknowledgment cleared: the printer layers to store.
    pub printers: Vec<Applied>,
    /// Every grant suspended (`view` only), the Assistant's too: the grants
    /// to store. Grants already suspended are left out.
    pub grants: Vec<AgentGrant>,
}

/// Work out the kill switch. Refused to anyone but a person: the tray, or a
/// paired phone that has not been removed.
pub fn plan_kill_switch(req: &KillSwitchRequest<'_>) -> Result<KillSwitchPlan, Reason> {
    check_actor(req.actor)?;
    let Actor::Person { user, .. } = req.actor else {
        return Err(Reason::HumanOnly {
            action: HumanOnlyAction::KillSwitch,
        });
    };
    let by = refab_config::Actor::User(user.clone());

    let mut printers = Vec::new();
    for stack in req.printers {
        let Some(layer) = stack.layer(Scope::Printer) else {
            continue;
        };
        let auto_on = layer.get(APPROVAL_MODE_KEY).is_some_and(|v| {
            serde_json::from_value::<ApprovalMode>(v.clone()).ok() != Some(ApprovalMode::AlwaysAsk)
        });
        let has_ack = layer.get(BED_CLEAR_ACK_KEY).is_some_and(|v| !v.is_null());
        if !auto_on && !has_ack {
            continue;
        }
        let off = [Write::set(APPROVAL_MODE_KEY, ApprovalMode::AlwaysAsk)];
        let applied = match refab_config::apply_change(stack, Scope::Printer, &by, req.now, &off) {
            Ok(applied) => applied,
            // The kill switch never fails on a stored layer the rules no
            // longer like: turn it off and clear the acknowledgment directly.
            Err(_) => {
                let mut map = layer.to_map();
                map.insert(
                    APPROVAL_MODE_KEY.into(),
                    serde_json::to_value(ApprovalMode::AlwaysAsk).expect("serializes"),
                );
                map.remove(BED_CLEAR_ACK_KEY);
                let layer = Layer::from_map(Scope::Printer, layer.printer().cloned(), map)
                    .expect("keys of a stored printer layer are printer keys");
                Applied {
                    layer,
                    writes: vec![
                        Write::set(APPROVAL_MODE_KEY, ApprovalMode::AlwaysAsk),
                        Write::unset(BED_CLEAR_ACK_KEY),
                    ],
                }
            }
        };
        printers.push(applied);
    }

    let mut grants = Vec::new();
    for grant in req.grants.iter().filter(|g| !g.suspended) {
        let suspended = grant
            .change("suspended", Value::Bool(true), &by)
            .unwrap_or_else(|_| AgentGrant {
                suspended: true,
                ..grant.clone()
            });
        grants.push(suspended);
    }

    Ok(KillSwitchPlan {
        cancel: req.running_jobs.to_vec(),
        hold: req.queued_jobs.to_vec(),
        printers,
        grants,
    })
}

/// Auto-approve off on one printer, with the standing acknowledgment
/// cleared, as the system writes it when something ends it (safety policy,
/// "What ends it"; ADR-0047): the printer layer to store, or `None` when it
/// is already off with no acknowledgment. The system only ever turns these
/// off, so the layer is built directly rather than through the ownership
/// rules (which keep both fields to a person).
pub fn auto_approve_off(stack: &LayerStack) -> Option<Applied> {
    let layer = stack.layer(Scope::Printer)?;
    let auto_on = layer.get(APPROVAL_MODE_KEY).is_some_and(|v| {
        serde_json::from_value::<ApprovalMode>(v.clone()).ok() != Some(ApprovalMode::AlwaysAsk)
    });
    let has_ack = layer.get(BED_CLEAR_ACK_KEY).is_some_and(|v| !v.is_null());
    if !auto_on && !has_ack {
        return None;
    }
    let mut map = layer.to_map();
    map.insert(
        APPROVAL_MODE_KEY.into(),
        serde_json::to_value(ApprovalMode::AlwaysAsk).expect("serializes"),
    );
    map.remove(BED_CLEAR_ACK_KEY);
    let layer = Layer::from_map(Scope::Printer, layer.printer().cloned(), map)
        .expect("keys of a stored printer layer are printer keys");
    Some(Applied {
        layer,
        writes: vec![
            Write::set(APPROVAL_MODE_KEY, ApprovalMode::AlwaysAsk),
            Write::unset(BED_CLEAR_ACK_KEY),
        ],
    })
}
