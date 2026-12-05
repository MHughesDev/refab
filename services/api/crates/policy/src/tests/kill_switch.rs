//! S11, the kill switch (safety policy, "Agent-specific protections";
//! ADR-0023). A `_policy` suffix marks the policy half; cancelling, holding,
//! storing and `config.sync` are the API's (M1-10).

use refab_config::{
    APPROVAL_MODE_KEY, AgentAccess, AgentGrant, ApprovalMode, BED_CLEAR_ACK_KEY, BedClearAck,
    GrantScope, Layer, LayerStack, ResolvedPrinter, Scope, Write,
};
use refab_protocol::{JobId, PrinterId};
use serde_json::json;

use super::fixtures::*;
use crate::{Action, Actor, Check, HumanOnlyAction, KillSwitchRequest, Reason, plan_kill_switch};

/// S3's world: Claude auto-approved on the Ender 3, PETG loaded, at night.
fn s3() -> World {
    let mut w = World::auto(&[claude()]);
    load(&mut w.settings, "PETG");
    w
}

/// A PETG job inside every S3 limit.
fn petg_inside_limits() -> crate::JobFacts {
    crate::JobFacts {
        bed_c: 70,
        ..petg_job()
    }
}

// ---------------------------------------------------------------- S11

fn printer(n: u32) -> PrinterId {
    PrinterId::parse(&format!("prn_{}", ulid(n))).unwrap()
}

fn job(n: u32) -> JobId {
    JobId::parse(&format!("job_{}", ulid(n))).unwrap()
}

/// A printer stack with known caps, put into auto-approve for Claude by
/// the user, the way the app does it.
fn auto_stack(prn: PrinterId) -> LayerStack {
    let printer_layer = Layer::from_map(
        Scope::Printer,
        Some(prn.clone()),
        json!({"machine.max_nozzle_c": 260, "machine.max_bed_c": 110})
            .as_object()
            .unwrap()
            .clone(),
    )
    .unwrap();
    let stack = LayerStack::new(vec![Layer::new(Scope::Install), printer_layer]).unwrap();
    let on = refab_config::apply_change(
        &stack,
        Scope::Printer,
        &refab_config::Actor::User(user_id()),
        night(),
        &[
            Write::set(APPROVAL_MODE_KEY, ApprovalMode::AutoApprove),
            Write::set(
                BED_CLEAR_ACK_KEY,
                BedClearAck {
                    user: user_id(),
                    printer: prn,
                    at: night(),
                },
            ),
            Write::set("auto_approve.allowed_agents", vec![claude()]),
            Write::set("auto_approve.materials", vec!["PLA"]),
        ],
    )
    .unwrap();
    with_printer_layer(&stack, on.layer)
}

fn with_printer_layer(stack: &LayerStack, layer: Layer) -> LayerStack {
    let layers = stack
        .layers()
        .iter()
        .map(|l| {
            if l.scope() == Scope::Printer {
                layer.clone()
            } else {
                l.clone()
            }
        })
        .collect();
    LayerStack::new(layers).unwrap()
}

fn kill(
    actor: &Actor,
    printers: &[LayerStack],
    running: &[JobId],
    queued: &[JobId],
    grants: &[AgentGrant],
) -> Result<crate::KillSwitchPlan, Reason> {
    plan_kill_switch(&KillSwitchRequest {
        actor,
        now: night(),
        printers,
        running_jobs: running,
        queued_jobs: queued,
        grants,
    })
}

#[test]
fn kill_switch_cancels_running_jobs_policy() {
    let running = [job(1), job(2)];
    let plan = kill(&user(), &[], &running, &[job(3)], &[]).unwrap();
    assert_eq!(plan.cancel, running.to_vec());
}

#[test]
fn kill_switch_holds_queue_policy() {
    let queued = [job(3), job(4)];
    let plan = kill(&user(), &[], &[job(1)], &queued, &[]).unwrap();
    assert_eq!(plan.hold, queued.to_vec());
    assert!(!plan.cancel.contains(&job(3)));
}

#[test]
fn kill_switch_turns_off_auto_approve_everywhere_and_clears_ack_policy() {
    let stacks = [auto_stack(printer(1)), auto_stack(printer(2))];
    for s in &stacks {
        let p: ResolvedPrinter = s.resolve().printer().unwrap();
        assert_eq!(p.approval_mode, ApprovalMode::AutoApprove);
        assert!(p.auto_approve.bed_clear_ack.is_some());
    }
    let plan = kill(&user(), &stacks, &[], &[], &[]).unwrap();
    assert_eq!(plan.printers.len(), 2, "every printer that had it");
    for (stack, applied) in stacks.iter().zip(&plan.printers) {
        let after = with_printer_layer(stack, applied.layer.clone());
        let p: ResolvedPrinter = after.resolve().printer().unwrap();
        assert_eq!(p.approval_mode, ApprovalMode::AlwaysAsk);
        assert_eq!(p.auto_approve.bed_clear_ack, None, "ack cleared");
        assert!(applied.writes.contains(&Write::unset(BED_CLEAR_ACK_KEY)));
        // Even with agents re-enabled and the local tick, no standing start.
        let mut w = World::auto(&[claude()]);
        w.settings.approval_mode = p.approval_mode;
        w.settings.auto_approve = p.auto_approve;
        let d = w.decide(&agent(claude_grant()), &start(pla_job()));
        assert_eq!(d.reason(), Some(&Reason::AlwaysAsk));
    }
    // A printer already in always_ask is left alone.
    let plain = LayerStack::new(vec![
        Layer::new(Scope::Install),
        Layer::for_printer(printer(3)),
    ])
    .unwrap();
    assert!(
        kill(&user(), &[plain], &[], &[], &[])
            .unwrap()
            .printers
            .is_empty()
    );
}

#[test]
fn kill_switch_turns_off_a_stored_mode_it_cannot_read() {
    // Anything but a readable always_ask counts as on, and is turned off.
    let layer = Layer::from_map(
        Scope::Printer,
        Some(printer(4)),
        json!({"approval_mode": "bogus"})
            .as_object()
            .unwrap()
            .clone(),
    )
    .unwrap();
    let stack = LayerStack::new(vec![Layer::new(Scope::Install), layer]).unwrap();
    let plan = kill(&user(), &[stack], &[], &[], &[]).unwrap();
    assert_eq!(plan.printers.len(), 1);
    assert_eq!(
        plan.printers[0].layer.get(APPROVAL_MODE_KEY),
        Some(&json!("always_ask"))
    );
}

#[test]
fn kill_switch_suspends_agent_write_scopes_keeps_view() {
    let grants = [claude_grant(), chatgpt_grant(), assistant_grant()];
    let plan = kill(&user(), &[], &[], &[], &grants).unwrap();
    assert_eq!(plan.grants.len(), 3, "the Assistant's too");
    assert!(plan.grants.iter().all(|g| g.suspended));
    assert!(plan.grants.iter().all(|g| {
        [AgentAccess::Limited, AgentAccess::Full]
            .iter()
            .all(|l| g.effective_scopes(*l) == vec![GrantScope::View])
    }));

    // Once engaged, every agent keeps only `view`.
    let mut w = World::auto(&[claude(), assistant()]);
    w.install.kill_switch = true;
    for g in grants {
        let a = agent(g);
        assert!(w.decide(&a, &Action::View).is_allow());
        for action in [
            Action::Design,
            Action::Prepare,
            start(pla_job()),
            Action::Pause,
            Action::Cancel,
            Action::Home,
        ] {
            let d = w.decide(&a, &action);
            assert_eq!(
                (d.check, code(&d)),
                (Check::Scopes, "suspended_by_kill_switch"),
                "{action:?}"
            );
        }
    }
    // People are not suspended.
    assert!(w.decide(&user(), &Action::Cancel).is_allow());
}

#[test]
fn after_kill_switch_agent_start_refused() {
    let mut w = s3();
    w.install.kill_switch = true;
    for g in [claude_grant(), assistant_grant()] {
        for action in [
            start(petg_inside_limits()),
            approved_start(petg_inside_limits()),
        ] {
            let d = w.decide(&agent(g.clone()), &action);
            assert!(d.is_refuse(), "{d:?}");
            assert_eq!(
                d.reason(),
                Some(&Reason::SuspendedByKillSwitch {
                    scope: GrantScope::Print
                })
            );
        }
    }
}

#[test]
fn kill_switch_is_human_only() {
    for g in [claude_grant(), assistant_grant()] {
        let r = kill(&agent(g), &[], &[job(1)], &[], &[]).unwrap_err();
        assert_eq!(
            r,
            Reason::HumanOnly {
                action: HumanOnlyAction::KillSwitch
            }
        );
    }
    assert_eq!(
        kill(&Actor::Unauthenticated, &[], &[], &[], &[]).unwrap_err(),
        Reason::Unauthenticated
    );
    assert_eq!(
        kill(&removed_phone(), &[], &[], &[], &[])
            .unwrap_err()
            .code(),
        "phone_removed"
    );
}

/// A person presses it in the app or in the tray: a paired phone has all
/// four effects too.
#[test]
fn kill_switch_from_the_tray_or_a_phone() {
    let grants = [claude_grant(), assistant_grant()];
    for p in people() {
        let plan = kill(&p, &[auto_stack(printer(1))], &[job(1)], &[job(2)], &grants).unwrap();
        assert_eq!(plan.cancel, [job(1)]);
        assert_eq!(plan.hold, [job(2)]);
        assert_eq!(plan.printers.len(), 1);
        assert!(plan.grants.iter().all(|g| g.suspended));
        assert_eq!(plan.grants.len(), 2);
    }
}
