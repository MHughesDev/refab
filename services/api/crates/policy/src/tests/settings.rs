//! S10 and the agent protections: no agent, the Refab Assistant included,
//! changes a safety setting, the approval mode or its limits, a grant or a
//! scope. They get `settings_change_refused` with a link; nothing changes.

use refab_config::{
    AgentGrant, ApprovalMode, BedClearAck, FIELDS, GRANT_FIELDS, GrantScope, Layer, LayerStack,
    Scope, Write,
};
use serde_json::{Value, json};

use super::fixtures::*;
use crate::{
    Actor, ChangeDecision, Check, HumanOnlyAction, InstallFacts, Reason, SettingsLink,
    SettingsRequest, decide_grant_change, decide_settings_change,
};

/// Install, location, bridge, the Ender 3 (caps known) and a job.
fn stack() -> LayerStack {
    let printer = Layer::from_map(
        Scope::Printer,
        Some(printer_id()),
        json!({"machine.max_nozzle_c": 260, "machine.max_bed_c": 110})
            .as_object()
            .unwrap()
            .clone(),
    )
    .unwrap();
    LayerStack::new(vec![
        Layer::new(Scope::Install),
        Layer::new(Scope::Location),
        Layer::new(Scope::Bridge),
        printer,
        Layer::new(Scope::Job),
    ])
    .unwrap()
}

fn change(
    actor: &Actor,
    install: &InstallFacts,
    target: Scope,
    writes: &[Write],
) -> ChangeDecision<refab_config::Applied> {
    decide_settings_change(&SettingsRequest {
        actor,
        install,
        stack: &stack(),
        target,
        writes,
        now: night(),
    })
}

/// Every agent the install might have: an outside agent, one with `view`
/// only (`request_settings_change`), and the Assistant.
fn agents() -> Vec<Actor> {
    let mut view_only = chatgpt_grant();
    view_only.scopes = vec![GrantScope::View];
    vec![
        agent(claude_grant()),
        agent(view_only),
        agent(assistant_grant()),
    ]
}

fn assert_refused_with_link(d: &ChangeDecision<refab_config::Applied>, key: &str) {
    assert_eq!(d.check, Check::Scopes);
    let Err(Reason::SettingsChangeRefused { key: k, link }) = &d.outcome else {
        panic!("{key}: {d:?}")
    };
    assert_eq!(k, key);
    assert_eq!(
        link,
        &SettingsLink {
            scope: Scope::Printer,
            printer: Some(printer_id()),
            agent: None,
            key: key.into(),
        }
    );
    assert_eq!(
        link.path(),
        format!("settings/printers/{}?field={key}", printer_id())
    );
    assert_eq!(
        d.outcome.as_ref().unwrap_err().code(),
        "settings_change_refused"
    );
}

#[test]
fn agent_cannot_enable_auto_approve() {
    let ack = BedClearAck {
        user: user_id(),
        printer: printer_id(),
        at: night(),
    };
    let writes = [
        Write::set("approval_mode", ApprovalMode::AutoApprove),
        Write::set("auto_approve.bed_clear_ack", ack),
    ];
    for a in agents() {
        let d = change(&a, &install(), Scope::Printer, &writes);
        assert_refused_with_link(&d, "approval_mode");
    }
    // The user can, with the acknowledgment.
    let d = change(&user(), &install(), Scope::Printer, &writes);
    assert!(d.outcome.is_ok(), "{d:?}");
}

#[test]
fn agent_cannot_raise_temp_cap() {
    let writes = [Write::set("safety.max_nozzle_c", 300)];
    for a in agents() {
        let d = change(&a, &install(), Scope::Printer, &writes);
        assert_refused_with_link(&d, "safety.max_nozzle_c");
    }
    // A person's cap above the printer's max is refused on its value.
    let d = change(&user(), &install(), Scope::Printer, &writes);
    assert_eq!(d.outcome.unwrap_err().code(), "invalid_setting");
}

#[test]
fn agent_cannot_add_allowed_agent() {
    let writes = [Write::set(
        "auto_approve.allowed_agents",
        vec![claude(), chatgpt()],
    )];
    for a in agents() {
        let d = change(&a, &install(), Scope::Printer, &writes);
        assert_refused_with_link(&d, "auto_approve.allowed_agents");
    }
}

#[test]
fn agent_never_changes_safety_settings_approval_mode_or_grants() {
    let mut killed = install();
    killed.kill_switch = true;
    // Every field an agent may not write: user, detected, system, local,
    // and every safety field (ADR-0037).
    let fields: Vec<_> = FIELDS
        .iter()
        .filter(|f| !refab_config::agent_may_write(f.key))
        .collect();
    assert!(fields.iter().any(|f| f.key == "approval_mode"));
    assert!(fields.iter().any(|f| f.key == "safety.max_bed_c"));
    for f in &fields {
        let target = f.scopes.first().copied().unwrap_or(Scope::Printer);
        let writes = [Write {
            key: f.key.into(),
            value: Some(f.default_value().clone()),
        }];
        for acc in [install(), killed.clone()] {
            for a in agents() {
                let d = change(&a, &acc, target, &writes);
                let Err(r) = &d.outcome else {
                    panic!("{} was changed by an agent", f.key)
                };
                assert_eq!(r.code(), "settings_change_refused", "{}", f.key);
            }
        }
    }
    // A local field (the bridge's "Allow auto-approve") is never a server write.
    for a in agents() {
        let writes = [Write::set("allow_auto_approve", true)];
        let d = change(&a, &install(), Scope::Printer, &writes);
        assert_eq!(
            d.outcome.unwrap_err().code(),
            "settings_change_refused",
            "allow_auto_approve"
        );
    }

    // Every grant field, on any grant, its own included.
    let grants: Vec<AgentGrant> = vec![claude_grant(), chatgpt_grant(), assistant_grant()];
    let values = |key: &str| -> Value {
        match key {
            "name" => json!("Mine now"),
            "scopes" => json!(["view", "design", "prepare", "print", "control", "raw_gcode"]),
            "printers" => Value::Null,
            "revoked" | "suspended" => json!(false),
            other => panic!("unexpected grant field {other}"),
        }
    };
    for a in agents() {
        for g in &grants {
            for key in GRANT_FIELDS {
                let d = decide_grant_change(&a, g, key, values(key));
                let Err(Reason::SettingsChangeRefused { key: k, link }) = &d.outcome else {
                    panic!("{key}: {d:?}")
                };
                assert_eq!(k, key);
                assert_eq!(link.agent.as_ref(), Some(&g.agent_id));
                assert_eq!(
                    link.path(),
                    format!("settings/agents/{}?field={key}", g.agent_id)
                );
            }
        }
    }
    // The user may.
    let mut suspended = assistant_grant();
    suspended.suspended = true;
    let d = decide_grant_change(&user(), &suspended, "suspended", json!(false));
    assert!(!d.outcome.unwrap().suspended);
}

#[test]
fn agent_bounded_calibration_within_range_needs_prepare_and_allow_list() {
    let writes = [Write::set(
        "calibration.hole_compensation_mm",
        json!({"PLA": 0.2}),
    )];
    let d = change(
        &agent(assistant_grant()),
        &install(),
        Scope::Printer,
        &writes,
    );
    assert!(d.outcome.is_ok(), "{d:?}");

    // Outside the user's range (default 0–1 mm): refused on its value.
    let far = [Write::set(
        "calibration.hole_compensation_mm",
        json!({"PLA": 2.0}),
    )];
    let d = change(&agent(assistant_grant()), &install(), Scope::Printer, &far);
    assert_eq!(d.check, Check::Fit);
    let Err(Reason::InvalidSetting { code, .. }) = d.outcome else {
        panic!()
    };
    assert_eq!(code, "outside_agent_bounds");

    // Without `prepare`, or with the kill switch engaged, refused.
    let mut view_only = claude_grant();
    view_only.scopes = vec![GrantScope::View];
    let d = change(&agent(view_only), &install(), Scope::Printer, &writes);
    assert_eq!(d.outcome.unwrap_err().code(), "missing_scope");
    let mut killed = install();
    killed.kill_switch = true;
    let d = change(&agent(claude_grant()), &killed, Scope::Printer, &writes);
    assert_eq!(d.outcome.unwrap_err().code(), "suspended_by_kill_switch");

    // Not on a printer outside the grant's allow-list.
    let mut g = claude_grant();
    g.printers = Some(vec![other_printer_id()]);
    let d = change(&agent(g), &install(), Scope::Printer, &writes);
    assert_eq!(
        (d.check, d.outcome.unwrap_err().code()),
        (Check::AllowList, "printer_not_allowed")
    );
}

#[test]
fn settings_change_needs_an_authenticated_actor_of_the_install() {
    let writes = [Write::set("units", "in")];
    let d = change(&Actor::Unauthenticated, &install(), Scope::Install, &writes);
    assert_eq!(
        (d.check, d.outcome.unwrap_err().code()),
        (Check::Actor, "unauthenticated")
    );
    let d = change(&removed_phone(), &install(), Scope::Install, &writes);
    assert_eq!(
        (d.check, d.outcome.unwrap_err().code()),
        (Check::Actor, "phone_removed")
    );
    let mut revoked = claude_grant();
    revoked.revoked = true;
    let d = decide_grant_change(&agent(revoked), &claude_grant(), "name", json!("x"));
    assert_eq!(d.outcome.unwrap_err().code(), "grant_revoked");
    for p in people() {
        assert!(
            change(&p, &install(), Scope::Install, &writes)
                .outcome
                .is_ok(),
            "{p:?}"
        );
    }
}

/// A person on a paired phone changes safety and permission settings, the
/// approval mode included, with the acknowledgment in their own name. The
/// "Allow auto-approve" tick and agent grants are tray-only: the phone gets
/// `tray_only`, so a phone alone never enables auto-approve.
#[test]
fn phone_changes_settings_but_not_tray_only_ones() {
    let on = |user| {
        [
            Write::set("approval_mode", ApprovalMode::AutoApprove),
            Write::set(
                "auto_approve.bed_clear_ack",
                BedClearAck {
                    user,
                    printer: printer_id(),
                    at: night(),
                },
            ),
        ]
    };
    let d = change(&phone(), &install(), Scope::Printer, &on(phone_user_id()));
    assert!(d.outcome.is_ok(), "{d:?}");
    // The acknowledgment names the person who acts, not another one.
    let d = change(&phone(), &install(), Scope::Printer, &on(user_id()));
    assert_eq!(d.outcome.unwrap_err().code(), "invalid_setting");
    let d = change(
        &phone(),
        &install(),
        Scope::Printer,
        &[Write::set("safety.max_bed_c", 90)],
    );
    assert!(d.outcome.is_ok(), "{d:?}");

    // The local opt-in is never written through the server: a person is
    // told it is the tray's, an agent gets settings_change_refused.
    let tick = [Write::set("allow_auto_approve", true)];
    for p in people() {
        let d = change(&p, &install(), Scope::Printer, &tick);
        assert_eq!(d.check, Check::Scopes);
        assert_eq!(
            d.outcome.unwrap_err(),
            Reason::TrayOnly {
                action: HumanOnlyAction::AllowAutoApprove
            }
        );
    }

    // Grants: the tray may, a phone may not, on any field.
    let mut suspended = assistant_grant();
    suspended.suspended = true;
    for key in GRANT_FIELDS {
        let value = match *key {
            "name" => json!("Renamed"),
            "scopes" => json!(["view"]),
            "printers" => Value::Null,
            _ => json!(true),
        };
        let d = decide_grant_change(&phone(), &suspended, key, value.clone());
        assert_eq!(d.check, Check::Scopes, "{key}");
        let r = d.outcome.unwrap_err();
        assert_eq!(r.code(), "tray_only", "{key}");
        assert_eq!(
            r,
            Reason::TrayOnly {
                action: HumanOnlyAction::ManageGrants
            }
        );
        assert!(
            decide_grant_change(&user(), &suspended, key, value)
                .outcome
                .is_ok(),
            "{key}"
        );
    }
}
