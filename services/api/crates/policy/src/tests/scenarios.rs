//! The server-layer scenario tests of the safety policy ("Required test
//! cases"). A `_policy` suffix marks the policy half of a scenario whose
//! other half (requeue, approval request) is the API's. S10 is in
//! `settings.rs`, S11 in `kill_switch.rs`.

use refab_config::{AgentAccess, ApprovalMode};
use refab_protocol::AutoApproveLimits;
use refab_protocol::events::{Heater, PauseReason, PrinterState};

use super::fixtures::*;
use crate::{Action, Check, Grounds, HumanApproval, HumanOnlyAction, Reason};

/// S3: Claude is auto-approved on the Ender 3, PETG loaded, at night.
fn s3() -> World {
    let mut w = World::auto(&[claude()]);
    load(&mut w.settings, "PETG");
    w
}

fn standing_limits_of(w: &World) -> AutoApproveLimits {
    w.settings.standing_limits(&claude()).unwrap()
}

// ---------------------------------------------------------------- S3

#[test]
fn auto_approve_bed_temp_over_limit_needs_human() {
    let w = s3();
    let d = w.decide(&agent(claude_grant()), &start(petg_job()));
    assert!(d.is_needs_human());
    assert_eq!(d.check, Check::ApprovalMode);
    let r = d.reason().unwrap();
    assert_eq!(
        r,
        &Reason::OverAutoApproveTemp {
            heater: Heater::Bed,
            value_c: 80,
            limit_c: 70,
        }
    );
    // Names the limit, in words and as a key.
    assert_eq!(
        r.to_string(),
        "bed temperature 80 °C is over the 70 °C auto-approve limit"
    );
    assert_eq!(r.limit(), Some("auto_approve.max_bed_c"));
    assert_eq!(r.code(), "over_auto_approve_limit");
    // No token: there are no grounds to mint one from. (Creating the
    // approval request is M1-10's half.)
    assert!(d.grounds().is_none());
}

#[test]
fn auto_approve_outside_allowed_hours_needs_human() {
    let mut w = s3();
    w.now = afternoon();
    let d = w.decide(&agent(claude_grant()), &start(pla_job_loaded_petg()));
    assert!(d.is_needs_human());
    assert_eq!(
        d.reason(),
        Some(&Reason::OutsideAllowedHours {
            window: w.settings.auto_approve.allowed_hours.unwrap(),
            local: hm(14, 0),
        })
    );
    assert_eq!(
        d.reason().unwrap().to_string(),
        "it is 14:00, outside the auto-approve hours 22:00–06:00"
    );
    assert_eq!(
        d.reason().unwrap().limit(),
        Some("auto_approve.allowed_hours")
    );
    // Without a known time zone, allowed hours cannot hold either.
    w.now = night();
    w.install.utc_offset_s = None;
    let d = w.decide(&agent(claude_grant()), &start(pla_job_loaded_petg()));
    assert!(d.is_needs_human());
    assert_eq!(code(&d), "outside_allowed_hours");
}

/// A PETG job inside every S3 limit.
fn pla_job_loaded_petg() -> crate::JobFacts {
    crate::JobFacts {
        bed_c: 70,
        ..petg_job()
    }
}

#[test]
fn auto_approve_material_not_allowed_needs_human() {
    let mut w = s3();
    load(&mut w.settings, "ABS");
    let job = crate::JobFacts {
        material: "ABS".into(),
        ..pla_job_loaded_petg()
    };
    let d = w.decide(&agent(claude_grant()), &start(job));
    assert!(d.is_needs_human());
    assert_eq!(d.check, Check::ApprovalMode);
    assert_eq!(
        d.reason().unwrap().to_string(),
        "ABS is not an auto-approved material (allowed: PLA, PETG)"
    );
    assert_eq!(d.reason().unwrap().limit(), Some("auto_approve.materials"));
    // Empty list: no material is auto-approved.
    w.settings.auto_approve.materials.clear();
    load(&mut w.settings, "PLA");
    let d = w.decide(&agent(claude_grant()), &start(pla_job()));
    assert_eq!(code(&d), "material_not_auto_approved");
    assert!(d.reason().unwrap().to_string().ends_with("(allowed: none)"));
}

#[test]
fn auto_approve_duration_over_limit_needs_human() {
    let w = s3();
    let job = crate::JobFacts {
        duration_s: Some(9 * 3600 + 30 * 60),
        ..pla_job_loaded_petg()
    };
    let d = w.decide(&agent(claude_grant()), &start(job));
    assert!(d.is_needs_human());
    assert_eq!(
        d.reason().unwrap().to_string(),
        "print duration 9 h 30 min is over the 8 h auto-approve limit"
    );
    assert_eq!(
        d.reason().unwrap().limit(),
        Some("auto_approve.max_duration_s")
    );
}

#[test]
fn auto_approve_agent_not_allowed_needs_human() {
    let w = s3();
    let d = w.decide(&agent(chatgpt_grant()), &start(pla_job_loaded_petg()));
    assert!(d.is_needs_human());
    assert_eq!(
        d.reason(),
        Some(&Reason::AgentNotAutoApproved { agent: chatgpt() })
    );
    assert_eq!(
        d.reason().unwrap().limit(),
        Some("auto_approve.allowed_agents")
    );
}

#[test]
fn auto_approve_inside_limits_allows_standing() {
    let w = s3();
    let d = w.decide(&agent(claude_grant()), &start(pla_job_loaded_petg()));
    assert_eq!(d.check, Check::ApprovalMode);
    assert_eq!(
        d.grounds(),
        Some(&Grounds::Standing {
            ack: w.settings.auto_approve.bed_clear_ack.clone().unwrap(),
            limits: AutoApproveLimits {
                agent_id: claude(),
                materials: vec!["PLA".into(), "PETG".into()],
                max_nozzle_c: 250,
                max_bed_c: 70,
                max_duration_s: 8 * 3600,
            },
        })
    );
    assert_eq!(
        d.grounds(),
        Some(&Grounds::Standing {
            ack: w.settings.auto_approve.bed_clear_ack.clone().unwrap(),
            limits: standing_limits_of(&w),
        })
    );
    // Limits at the edge still hold.
    let edge = crate::JobFacts {
        nozzle_c: 250,
        bed_c: 70,
        duration_s: Some(8 * 3600),
        material: "petg".into(),
        ..petg_job()
    };
    assert!(w.decide(&agent(claude_grant()), &start(edge)).is_allow());
}

#[test]
fn auto_approve_limits_never_above_caps() {
    // `null` auto-approve limits stand for the caps, never more.
    let mut w = s3();
    w.settings.auto_approve.max_bed_c = None;
    w.settings.safety.max_bed_c = Some(75);
    let d = w.decide(&agent(claude_grant()), &start(petg_job()));
    // 80 °C is over the 75 °C cap: refused before the approval mode.
    assert_eq!((d.check, code(&d)), (Check::Fit, "over_cap"));
    let job = crate::JobFacts {
        bed_c: 75,
        ..petg_job()
    };
    let d = w.decide(&agent(claude_grant()), &start(job));
    let Some(Grounds::Standing { limits, .. }) = d.grounds() else {
        panic!("{d:?}")
    };
    assert_eq!(limits.max_bed_c, 75);
}

// ---------------------------------------------------------------- S8

#[test]
fn fault_resume_never_auto_approved() {
    let mut w = s3();
    // The same agent's start would be auto-approved here.
    assert!(
        w.decide(&agent(claude_grant()), &start(pla_job_loaded_petg()))
            .is_allow()
    );
    for reason in [
        PauseReason::Runout,
        PauseReason::Thermal,
        PauseReason::Error,
        PauseReason::FailedPrint,
        PauseReason::Interrupted,
        PauseReason::Panel,
    ] {
        w.state = PrinterState::Paused { reason };
        for g in [claude_grant(), assistant_grant()] {
            let d = w.decide(
                &agent(g),
                &Action::Resume {
                    human_approval: None,
                },
            );
            assert!(d.is_needs_human(), "{reason:?}");
            assert_eq!(d.reason(), Some(&Reason::FaultResume { reason }));
            assert!(d.grounds().is_none(), "never a standing approval");
        }
    }
    assert_eq!(
        Reason::FaultResume {
            reason: PauseReason::Runout
        }
        .to_string(),
        "resuming after a filament runout needs a person, in every approval mode"
    );
}

// ---------------------------------------------------------------- S9

/// The policy half of S9: a queued job is decided again, as the policy
/// stands now, before its fresh command. The policy keeps no memory of an
/// earlier allow. (Fresh command ID, expiry and token are M1-10's half.)
#[test]
fn queued_jobs_get_fresh_commands_after_reconnect_policy() {
    let mut w = s3();
    let job = start(pla_job_loaded_petg());
    let before = w.decide(&agent(claude_grant()), &job);
    assert!(before.is_allow());

    // The same facts give the same decision.
    assert_eq!(w.decide(&agent(claude_grant()), &job), before);

    // Limits tightened while the bridge was offline.
    w.settings.auto_approve.max_bed_c = Some(60);
    let d = w.decide(&agent(claude_grant()), &job);
    assert!(d.is_needs_human());
    assert_eq!(
        d.reason().unwrap().to_string(),
        "bed temperature 70 °C is over the 60 °C auto-approve limit"
    );

    // The local opt-in, reported again on reconnect, was unticked.
    let mut w = s3();
    w.local.allow_auto_approve = false;
    let d = w.decide(&agent(claude_grant()), &job);
    assert_eq!(d.reason(), Some(&Reason::AutoApproveNotAllowedLocally));

    // Auto-approve turned off meanwhile.
    let mut w = s3();
    w.settings.approval_mode = ApprovalMode::AlwaysAsk;
    w.settings.auto_approve.bed_clear_ack = None;
    let d = w.decide(&agent(claude_grant()), &job);
    assert_eq!(d.reason(), Some(&Reason::AlwaysAsk));
}

// ---------------------------------------------------------------- S13

#[test]
fn auto_approve_checked_per_agent() {
    let mut w = World::auto(&[claude(), assistant()]);
    load(&mut w.settings, "PLA");
    let job = start(pla_job());
    for (g, id) in [(claude_grant(), claude()), (assistant_grant(), assistant())] {
        let d = w.decide(&agent(g), &job);
        let Some(Grounds::Standing { limits, .. }) = d.grounds() else {
            panic!("{d:?}")
        };
        assert_eq!(limits.agent_id, id, "the token names this agent");
    }
    let d = w.decide(&agent(chatgpt_grant()), &job);
    assert_eq!(
        d.reason(),
        Some(&Reason::AgentNotAutoApproved { agent: chatgpt() })
    );
}

// ---------------------------------------------------------------- the Assistant

/// The Assistant's grant and an outside agent's grant get the same
/// decisions, everywhere, at either access level (ADR-0021, ADR-0059).
#[test]
fn assistant_grant_same_rules_as_mcp_agent() {
    let mcp = mcp_grant(claude(), "Claude");
    let asst = assistant_grant();

    let resume = |h: bool| Action::Resume {
        human_approval: h.then(|| HumanApproval {
            by_user: user_id(),
            at: night(),
        }),
    };
    let actions = [
        Action::View,
        Action::Camera,
        Action::Design,
        Action::Prepare,
        start(pla_job()),
        start(petg_job()),
        approved_start(pla_job()),
        Action::Pause,
        Action::Cancel,
        resume(false),
        resume(true),
        Action::Home,
        Action::SetTemperature {
            heater: Heater::Bed,
            target_c: 300.0,
        },
        Action::RawGcode,
        Action::HumanOnly(HumanOnlyAction::Approve),
        Action::HumanOnly(HumanOnlyAction::ConfirmBedClear),
        Action::HumanOnly(HumanOnlyAction::KillSwitch),
    ];
    let mut worlds = vec![
        World::always_ask(),
        World::auto(&[claude(), assistant()]),
        World::auto(&[]),
    ];
    let mut killed = World::auto(&[claude(), assistant()]);
    killed.install.kill_switch = true;
    worlds.push(killed);
    let mut faulted = World::auto(&[claude(), assistant()]);
    faulted.state = PrinterState::Paused {
        reason: PauseReason::Runout,
    };
    worlds.push(faulted);
    let mut limited = World::auto(&[claude(), assistant()]);
    limited.install.agent_access = AgentAccess::Limited;
    worlds.push(limited);

    for (i, w) in worlds.iter().enumerate() {
        for action in &actions {
            let a = w.decide(&agent(mcp.clone()), action);
            let b = w.decide(&agent(asst.clone()), action);
            assert_eq!(
                (a.kind(), a.check, code(&a)),
                (b.kind(), b.check, code(&b)),
                "world {i}, {action:?}"
            );
        }
    }
}

#[test]
fn suspended_grant_refused_except_view() {
    let mut w = World::auto(&[claude()]);
    for mut g in [claude_grant(), assistant_grant()] {
        g.suspended = true;
        let a = agent(g.clone());
        assert!(w.decide(&a, &Action::View).is_allow());
        assert!(w.decide(&a, &Action::Camera).is_allow());
        for action in [
            Action::Design,
            Action::Prepare,
            start(pla_job()),
            approved_start(pla_job()),
            Action::Pause,
            Action::Cancel,
            Action::Move,
        ] {
            let d = w.decide(&a, &action);
            assert!(d.is_refuse(), "{action:?}");
            assert_eq!(code(&d), "suspended_by_kill_switch", "{action:?}");
        }
        // Raw G-code is refused to every agent, suspended or not.
        assert_eq!(code(&w.decide(&a, &Action::RawGcode)), "human_only");
        // Under Limited too, a suspended grant keeps `view` only.
        w.install.agent_access = AgentAccess::Limited;
        assert!(w.decide(&a, &Action::View).is_allow());
        assert_eq!(
            code(&w.decide(&a, &Action::Prepare)),
            "suspended_by_kill_switch"
        );
        w.install.agent_access = AgentAccess::Full;
    }
    // A revoked grant has no scope at all.
    let mut g = claude_grant();
    g.revoked = true;
    assert_eq!(code(&w.decide(&agent(g), &Action::View)), "grant_revoked");
}
