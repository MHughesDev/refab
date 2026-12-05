//! ADR-0037: the class rule for settings changes and the auto-approve
//! confirmation rule (safety policy, "Setting classes"). One unit test per
//! rule; the API's halves (the tools, the routes, the marks) are in
//! `refab-api`.

use refab_config::{
    AgentGrant, Class, FIELDS, Layer, LayerStack, POLICY_RELIED_SETUP_KEYS, Scope, Write, class_of,
};
use serde_json::json;

use super::fixtures::*;
use crate::{
    Actor, Check, Grounds, Outcome, Reason, SettingsRequest, agent_class_refusal,
    confirm_setup_values, decide_settings_change, decide_with_setup_marks,
};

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
        Layer::new(Scope::Bridge),
        printer,
    ])
    .unwrap()
}

fn decide(
    actor: &Actor,
    install: &crate::InstallFacts,
    target: Scope,
    writes: &[Write],
) -> crate::ChangeDecision<refab_config::Applied> {
    decide_settings_change(&SettingsRequest {
        actor,
        install,
        stack: &stack(),
        target,
        writes,
        now: night(),
    })
}

fn agents() -> Vec<AgentGrant> {
    vec![claude_grant(), assistant_grant()]
}

/// The safety keys of the class tables in `configuration.md`, read from the
/// spec (`agent_cannot_write_any_safety_key` is generated from it).
fn spec_safety_keys() -> Vec<String> {
    let spec = include_str!("../../../../../../docs/specs/configuration.md").replace("\r\n", "\n");
    let section = spec
        .split("\n## Classes: set-up and safety")
        .nth(1)
        .unwrap()
        .split("\n### Source marks")
        .next()
        .unwrap()
        .to_owned();
    let mut keys = Vec::new();
    for line in section.lines() {
        let line = line.replace("\\|", "/");
        let cells: Vec<&str> = line.split('|').map(str::trim).collect();
        if cells.len() < 5 || !cells[1].starts_with('`') || cells[3] != "safety" {
            continue;
        }
        let first = cells[1].split(" (").next().unwrap();
        keys.extend(first.split('`').skip(1).step_by(2).map(str::to_owned));
    }
    keys
}

/// The class rule, policy half: for every key of class `safety` in the
/// spec's tables, an agent's write (the Assistant's included, with every
/// scope) is `settings_change_refused` with a link, and nothing is applied.
/// One case per key; every failing key is named.
#[test]
fn agent_cannot_write_any_safety_key_policy() {
    let keys = spec_safety_keys();
    assert!(keys.len() > 60, "{} safety keys", keys.len());
    let mut changed = Vec::new();
    for key in &keys {
        assert_eq!(class_of(key), Class::Safety, "{key}");
        let target = refab_config::field(key)
            .and_then(|f| f.scopes.first().copied())
            .unwrap_or(Scope::Printer);
        let target = if target == Scope::Location {
            Scope::Printer
        } else {
            target
        };
        let value = refab_config::field(key).map_or(json!(null), |f| f.default_value().clone());
        for g in agents() {
            let d = decide(
                &agent(g),
                &install(),
                target,
                &[Write {
                    key: key.clone(),
                    value: Some(value.clone()),
                }],
            );
            match &d.outcome {
                Err(Reason::SettingsChangeRefused { key: k, .. }) if k == key => {
                    assert_eq!(d.check, Check::Scopes);
                }
                other => changed.push(format!("{key}: {other:?}")),
            }
        }
    }
    assert!(changed.is_empty(), "{changed:#?}");
}

/// A key that is not a field is safety: refused to an agent with
/// `settings_change_refused`, before its value is looked at.
#[test]
fn unknown_key_refused_to_agent_as_safety() {
    for key in ["machine.nozzle", "access_code", "model_api_key", "x"] {
        let d = decide(
            &agent(assistant_grant()),
            &install(),
            Scope::Printer,
            &[Write::set(key, 1)],
        );
        assert_eq!(
            d.outcome.unwrap_err().code(),
            "settings_change_refused",
            "{key}"
        );
    }
    assert_eq!(
        agent_class_refusal(Scope::Printer, ["machine.nozzle_diameter_mm", "nope"]),
        Some("nope")
    );
}

/// One safety key refuses the whole change, even beside set-up keys.
#[test]
fn one_safety_key_refuses_the_whole_change() {
    let d = decide(
        &agent(assistant_grant()),
        &install(),
        Scope::Printer,
        &[
            Write::set("machine.nozzle_diameter_mm", 0.6),
            Write::set("approval_mode", "auto_approve"),
        ],
    );
    let Err(Reason::SettingsChangeRefused { key, .. }) = d.outcome else {
        panic!("{d:?}")
    };
    assert_eq!(key, "approval_mode");
}

/// A set-up key settable elsewhere (an install or job key) is not a
/// printer's set-up key: refused to an agent on a printer.
#[test]
fn setup_key_of_another_layer_refused_on_a_printer() {
    for key in ["units", "default_material", "job.material", "bridge.name"] {
        assert_eq!(
            agent_class_refusal(Scope::Printer, [key]),
            Some(key),
            "{key}"
        );
    }
}

/// An agent with `prepare` writes a printer's set-up keys; without
/// `prepare` (a `view`-only grant, or the kill switch) it cannot, and a
/// printer outside its allow-list is refused.
#[test]
fn agent_writes_setup_key_with_prepare_only() {
    let writes = [
        Write::set("machine.nozzle_diameter_mm", 0.6),
        Write::set("machine.nozzle_material", "hardened_steel"),
        Write::set("materials_loaded", json!([{"slot": 0, "material": "PETG"}])),
    ];
    for g in agents() {
        let d = decide(&agent(g), &install(), Scope::Printer, &writes);
        let applied = d.outcome.unwrap();
        assert_eq!(applied.writes.len(), 3);
    }
    // `prepare` is in both levels (ADR-0059): Limited writes them too.
    let mut limited = install();
    limited.agent_access = refab_config::AgentAccess::Limited;
    let d = decide(&agent(claude_grant()), &limited, Scope::Printer, &writes);
    assert!(d.outcome.is_ok());
    // A revoked grant has no scope at all.
    let mut revoked = claude_grant();
    revoked.revoked = true;
    let d = decide(&agent(revoked), &install(), Scope::Printer, &writes);
    assert!(d.outcome.is_err());
    let mut killed = install();
    killed.kill_switch = true;
    let d = decide(&agent(assistant_grant()), &killed, Scope::Printer, &writes);
    assert_eq!(d.outcome.unwrap_err().code(), "suspended_by_kill_switch");
    // A person writes them too.
    assert!(
        decide(&user(), &install(), Scope::Printer, &writes)
            .outcome
            .is_ok()
    );
}

/// Every field an agent may write is a set-up field: no safety field is
/// writable through the policy whatever its owner.
#[test]
fn only_setup_fields_pass_the_class_rule() {
    for f in FIELDS {
        if agent_class_refusal(Scope::Printer, [f.key]).is_none() {
            assert_eq!(f.class, Class::Setup, "{}", f.key);
        }
    }
}

// ---------------------------------------------------------------- confirmation

/// S3's world (Claude auto-approved, PETG loaded, at night) and a start
/// inside every limit.
fn auto_world() -> World {
    let mut w = World::auto(&[claude()]);
    load(&mut w.settings, "PETG");
    w
}

fn inside_limits() -> crate::Action {
    start(crate::JobFacts {
        bed_c: 70,
        ..petg_job()
    })
}

fn decide_marks(
    w: &World,
    actor: &Actor,
    action: &crate::Action,
    unconfirmed: &[&str],
) -> crate::Decision {
    decide_with_setup_marks(
        &crate::Request {
            actor,
            install: &w.install,
            printer: crate::PrinterRef::OnInstall(w.printer()),
            action,
            now: w.now,
        },
        unconfirmed,
    )
}

/// The policy half of `auto_approve_needs_person_confirmation_of_agent_set_
/// nozzle_and_material`: under `auto_approve`, a start inside every limit is
/// `needs_human` (`unconfirmed_setup_value`, naming the key) while the
/// nozzle or the loaded material is an agent's unconfirmed value; once
/// confirmed (no unconfirmed key), it is allowed with a standing approval.
#[test]
fn auto_approve_needs_person_confirmation_of_agent_set_nozzle_and_material_policy() {
    let w = auto_world();
    let claude = agent(claude_grant());
    for key in POLICY_RELIED_SETUP_KEYS {
        let d = decide_marks(&w, &claude, &inside_limits(), &[key]);
        assert_eq!(d.check, Check::ApprovalMode);
        assert_eq!(
            d.outcome,
            Outcome::NeedsHuman(Reason::UnconfirmedSetupValue {
                key: (*key).to_owned()
            })
        );
        let r = d.reason().unwrap();
        assert_eq!(r.code(), "unconfirmed_setup_value");
        assert_eq!(r.limit(), Some(*key));
        assert!(r.to_string().contains("no person has confirmed it"), "{r}");
    }
    // Confirmed: allowed, standing.
    let d = decide_marks(&w, &claude, &inside_limits(), &[]);
    assert!(
        matches!(d.grounds(), Some(Grounds::Standing { .. })),
        "{d:?}"
    );
    // An unconfirmed key the policy does not rely on changes nothing.
    let d = decide_marks(&w, &claude, &inside_limits(), &["machine.bed_surface"]);
    assert!(
        matches!(d.grounds(), Some(Grounds::Standing { .. })),
        "{d:?}"
    );
}

/// Under `always_ask` the rule adds nothing: the start needs a person
/// anyway, and a person's approval (which confirms what the card showed) is
/// allowed whatever the marks.
#[test]
fn confirmation_rule_leaves_a_persons_approval_and_always_ask_alone() {
    let mut w = World::always_ask();
    load(&mut w.settings, "PETG");
    let claude = agent(claude_grant());
    let unconfirmed = POLICY_RELIED_SETUP_KEYS;
    let d = decide_marks(&w, &claude, &inside_limits(), unconfirmed);
    assert_eq!(d.reason(), Some(&Reason::AlwaysAsk));
    let d = decide_marks(&w, &claude, &approved_start(petg_job()), unconfirmed);
    assert!(matches!(d.grounds(), Some(Grounds::Person { .. })), "{d:?}");
    let w = auto_world();
    let d = decide_marks(&w, &user(), &inside_limits(), unconfirmed);
    assert!(matches!(d.grounds(), Some(Grounds::Person { .. })), "{d:?}");
    // A refusal stays a refusal.
    let refused = crate::Decision {
        outcome: Outcome::Refuse(Reason::PrinterDisabled),
        check: Check::Schedule,
    };
    assert_eq!(confirm_setup_values(refused.clone(), unconfirmed), refused);
}
