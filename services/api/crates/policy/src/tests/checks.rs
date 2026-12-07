//! One test per check, in the spec's order, and the first failing check is
//! the one reported.

use refab_config::{AgentAccess, GrantScope, QuietHours, RemoteAction, TimeWindow};
use refab_protocol::events::{Heater, PauseReason, PrinterState};

use super::fixtures::*;
use crate::{
    Action, ActionClass, Actor, ActorRef, Check, Grounds, HumanOnlyAction, PrinterRef, Reason,
    UnknownFact, Via,
};

// ---------------------------------------------------------------- 1. actor

#[test]
fn check_1_actor_unauthenticated_refused() {
    let w = World::always_ask();
    let d = w.decide(&Actor::Unauthenticated, &Action::View);
    assert_eq!(d.check, Check::Actor);
    assert!(d.is_refuse());
    assert_eq!(d.reason(), Some(&Reason::Unauthenticated));
}

#[test]
fn check_1_actor_removed_phone_refused() {
    let w = World::always_ask();
    for action in [Action::View, Action::Pause, approved_start(pla_job())] {
        let d = w.decide(&removed_phone(), &action);
        assert_eq!((d.check, code(&d)), (Check::Actor, "phone_removed"));
        assert!(d.is_refuse());
        assert_eq!(
            d.reason(),
            Some(&Reason::PhoneRemoved {
                user: phone_user_id()
            })
        );
    }
}

/// Check 1 (ADR-0028): only the tray, a paired phone that has not been
/// removed, or an agent grant that is not revoked. There are no accounts:
/// every credential the API accepts is of this install, and nothing else
/// passes.
#[test]
fn person_or_grant_of_this_install_only() {
    let w = World::always_ask();
    let mut revoked = claude_grant();
    revoked.revoked = true;
    let mut revoked_assistant = assistant_grant();
    revoked_assistant.revoked = true;
    let refused = [
        (Actor::Unauthenticated, "unauthenticated"),
        (removed_phone(), "phone_removed"),
        (agent(revoked), "grant_revoked"),
        (agent(revoked_assistant), "grant_revoked"),
    ];
    let allowed = [
        user(),
        phone(),
        agent(claude_grant()),
        agent(assistant_grant()),
    ];
    for action in [Action::View, Action::Pause, Action::Prepare] {
        for (actor, want) in &refused {
            let d = w.decide(actor, &action);
            assert_eq!((d.check, code(&d)), (Check::Actor, *want), "{actor:?}");
            let d = w.decide_no_printer(actor, &Action::Design);
            assert_eq!((d.check, code(&d)), (Check::Actor, *want), "{actor:?}");
        }
        for actor in &allowed {
            assert!(w.decide(actor, &action).is_allow(), "{actor:?} {action:?}");
        }
    }

    // A person is the tray or a phone: both approve a start themselves; a
    // removed phone approves nothing.
    for (actor, by) in [(user(), user_id()), (phone(), phone_user_id())] {
        let d = w.decide(&actor, &start(pla_job()));
        let Some(Grounds::Person { by_user, .. }) = d.grounds() else {
            panic!("{actor:?}: {d:?}")
        };
        assert_eq!(by_user, &by);
    }
    assert!(w.decide(&removed_phone(), &start(pla_job())).is_refuse());
}

#[test]
fn check_1_actor_revoked_grant_refused() {
    let w = World::always_ask();
    let mut g = claude_grant();
    g.revoked = true;
    let d = w.decide(&agent(g), &Action::View);
    assert_eq!((d.check, code(&d)), (Check::Actor, "grant_revoked"));
    assert!(d.is_refuse());
}

// ---------------------------------------------------------------- 2. scopes

#[test]
fn check_2_scopes_missing_scope_refused() {
    let mut w = World::always_ask();
    // Limited has no `print` (ADR-0059).
    w.install.agent_access = AgentAccess::Limited;
    let d = w.decide(&agent(claude_grant()), &start(pla_job()));
    assert_eq!(d.check, Check::Scopes);
    assert_eq!(
        d.reason(),
        Some(&Reason::MissingScope {
            scope: GrantScope::Print
        })
    );
    assert!(d.reason().unwrap().to_string().contains("print scope"));
}

#[test]
fn check_2_scopes_each_action_needs_its_scope() {
    let w = World::always_ask();
    let cases = [
        (Action::View, GrantScope::View),
        (Action::Design, GrantScope::Design),
        (Action::Prepare, GrantScope::Prepare),
        (start(pla_job()), GrantScope::Print),
        (Action::Pause, GrantScope::Control),
        (Action::Cancel, GrantScope::Control),
        (Action::Home, GrantScope::Control),
        (Action::Query, GrantScope::View),
    ];
    for (action, scope) in cases {
        assert_eq!(action.scope(), Some(scope), "{action:?}");
        // Each level refuses exactly the scopes it does not give (ADR-0059).
        for level in [AgentAccess::Limited, AgentAccess::Full] {
            let mut w = w.clone();
            w.install.agent_access = level;
            let d = w.decide(&agent(claude_grant()), &action);
            if level.allows(scope) {
                assert_ne!(d.check, Check::Scopes, "{level:?} {action:?}: {d:?}");
            } else {
                assert_eq!(d.check, Check::Scopes, "{level:?} {action:?}");
                assert_eq!(
                    d.reason(),
                    Some(&Reason::MissingScope { scope }),
                    "{level:?} {action:?}"
                );
            }
        }
    }
    // No scope covers raw G-code: refused to every agent at any level.
    assert_eq!(Action::RawGcode.scope(), None);
    for level in [AgentAccess::Limited, AgentAccess::Full] {
        let mut w = w.clone();
        w.install.agent_access = level;
        w.settings.safety.raw_gcode_allowed = true;
        let d = w.decide(&agent(claude_grant()), &Action::RawGcode);
        assert_eq!((d.check, code(&d)), (Check::Scopes, "human_only"));
    }
}

#[test]
fn check_2_scopes_human_only_actions_refused_to_agents() {
    let w = World::always_ask();
    for a in [
        HumanOnlyAction::Approve,
        HumanOnlyAction::Deny,
        HumanOnlyAction::ConfirmBedClear,
        HumanOnlyAction::StopPrinter,
        HumanOnlyAction::KillSwitch,
        HumanOnlyAction::Secret,
        HumanOnlyAction::AllowAutoApprove,
        HumanOnlyAction::PairPhone,
        HumanOnlyAction::RemovePhone,
        HumanOnlyAction::ManageGrants,
        HumanOnlyAction::RemoteLink,
        HumanOnlyAction::AutoAddPrinters,
        HumanOnlyAction::RawGcode,
    ] {
        let d = w.decide(&agent(claude_grant()), &Action::HumanOnly(a));
        assert_eq!((d.check, code(&d)), (Check::Scopes, "human_only"), "{a:?}");
        let d = w.decide(&user(), &Action::HumanOnly(a));
        assert!(d.is_allow(), "{a:?}: {d:?}");
    }
}

/// Tray-only actions: the "Allow auto-approve" tick, pairing and removing
/// phones, and agent grants. A person at the PC may; a paired phone gets
/// `tray_only`; every other human-only action is open to a phone too.
#[test]
fn check_2_scopes_tray_only_actions_refused_to_phones() {
    let w = World::always_ask();
    let tray_only = [
        HumanOnlyAction::AllowAutoApprove,
        HumanOnlyAction::PairPhone,
        HumanOnlyAction::RemovePhone,
        HumanOnlyAction::ManageGrants,
        HumanOnlyAction::RemoteLink,
        HumanOnlyAction::AutoAddPrinters,
    ];
    for a in tray_only {
        assert!(a.is_tray_only());
        let d = w.decide(&phone(), &Action::HumanOnly(a));
        assert_eq!((d.check, code(&d)), (Check::Scopes, "tray_only"), "{a:?}");
        assert_eq!(d.reason(), Some(&Reason::TrayOnly { action: a }));
        assert!(
            d.reason()
                .unwrap()
                .to_string()
                .ends_with("only in the tray on the PC, not from a phone")
        );
        let d = w.decide_no_printer(&phone(), &Action::HumanOnly(a));
        assert_eq!(code(&d), "tray_only", "{a:?}");
        assert!(w.decide(&user(), &Action::HumanOnly(a)).is_allow(), "{a:?}");
    }
    for a in [
        HumanOnlyAction::Approve,
        HumanOnlyAction::Deny,
        HumanOnlyAction::ConfirmBedClear,
        HumanOnlyAction::StopPrinter,
        HumanOnlyAction::KillSwitch,
        HumanOnlyAction::Secret,
    ] {
        assert!(!a.is_tray_only());
        assert!(
            w.decide(&phone(), &Action::HumanOnly(a)).is_allow(),
            "{a:?}"
        );
    }
    // A person holds every scope, on a phone too.
    for action in [
        Action::RawGcode,
        Action::Home,
        Action::Pause,
        Action::Design,
    ] {
        let mut w = w.clone();
        w.settings.safety.raw_gcode_allowed = true;
        for p in people() {
            assert!(w.decide(&p, &action).is_allow(), "{p:?} {action:?}");
        }
    }
}

// ---------------------------------------------------------------- 3. allow-list

/// Every agent reaches every printer (ADR-0059): grants have no printer
/// list, so no agent is refused `printer_not_allowed`.
#[test]
fn every_agent_reaches_every_printer() {
    let w = World::always_ask();
    for g in [claude_grant(), chatgpt_grant(), assistant_grant()] {
        for action in [Action::View, Action::Prepare, Action::Pause] {
            let d = w.decide(&agent(g.clone()), &action);
            assert!(d.is_allow(), "{action:?}: {d:?}");
        }
    }
}

#[test]
fn check_3_allow_list_printer_not_on_install_refused() {
    let w = World::always_ask();
    let unknown = other_printer_id();
    for actor in [user(), phone(), agent(claude_grant())] {
        for action in [Action::View, Action::Design, start(pla_job())] {
            let d = w.decide_on(&actor, PrinterRef::NotOnInstall(&unknown), &action);
            assert_eq!(
                (d.check, code(&d)),
                (Check::AllowList, "printer_not_on_install")
            );
            assert_eq!(
                d.reason().unwrap().to_string(),
                format!("printer {unknown} is not on this install")
            );
        }
    }
}

#[test]
fn check_3_allow_list_printer_required() {
    let w = World::always_ask();
    let d = w.decide_no_printer(&agent(claude_grant()), &start(pla_job()));
    assert_eq!((d.check, code(&d)), (Check::AllowList, "printer_required"));
    assert!(
        w.decide_no_printer(&agent(claude_grant()), &Action::Design)
            .is_allow()
    );
}

// ---------------------------------------------------------------- 4. schedule

#[test]
fn check_4_schedule_disabled_printer_refused() {
    let mut w = World::always_ask();
    w.settings.identity.enabled = false;
    for action in [
        start(pla_job()),
        Action::Home,
        Action::SetTemperature {
            heater: Heater::Nozzle,
            target_c: 200.0,
        },
    ] {
        let d = w.decide(&user(), &action);
        assert_eq!((d.check, code(&d)), (Check::Schedule, "printer_disabled"));
    }
    // Observing and stopping a disabled printer stay allowed.
    assert!(w.decide(&user(), &Action::View).is_allow());
    assert!(w.decide(&agent(claude_grant()), &Action::Cancel).is_allow());
}

#[test]
fn check_4_schedule_outside_schedule_refused() {
    let mut w = World::always_ask();
    w.settings.queue.schedule = Some(TimeWindow {
        start: hm(8, 0),
        end: hm(20, 0),
    });
    let d = w.decide(&user(), &start(pla_job()));
    assert_eq!((d.check, code(&d)), (Check::Schedule, "outside_schedule"));
    let r = d.reason().unwrap();
    assert!(r.clears_with_time());
    assert_eq!(r.limit(), Some("queue.schedule"));
    assert_eq!(
        r.to_string(),
        "it is 22:30, outside the printer's start schedule 08:00–20:00"
    );
    w.now = afternoon();
    assert!(w.decide(&user(), &start(pla_job())).is_allow());
}

#[test]
fn check_4_schedule_uses_the_install_time_zone() {
    let mut w = World::always_ask();
    w.settings.queue.schedule = Some(TimeWindow {
        start: hm(8, 0),
        end: hm(20, 0),
    });
    w.now = at("2026-12-02T21:00:00Z");
    assert!(w.decide(&user(), &start(pla_job())).is_refuse());
    // UTC−5: 16:00 local.
    w.install.utc_offset_s = Some(-5 * 3600);
    assert!(w.decide(&user(), &start(pla_job())).is_allow());
    // No time zone: a set window cannot be checked.
    w.install.utc_offset_s = None;
    let d = w.decide(&user(), &start(pla_job()));
    assert_eq!((d.check, code(&d)), (Check::Schedule, "time_zone_unknown"));
}

#[test]
fn quiet_hours_block_start() {
    let mut w = World::always_ask();
    w.settings.quiet_hours = Some(QuietHours {
        start: hm(22, 0),
        end: hm(7, 0),
        no_starts: true,
        no_notifications: true,
    });
    for actor in [user(), agent(claude_grant())] {
        let d = w.decide(&actor, &approved_start(pla_job()));
        assert_eq!((d.check, code(&d)), (Check::Schedule, "quiet_hours"));
        assert!(d.is_refuse());
        assert_eq!(d.reason().unwrap().limit(), Some("quiet_hours"));
        assert!(d.reason().unwrap().clears_with_time());
    }
    // Quiet hours stop starts only: pausing, heating and resuming are not starts.
    assert!(w.decide(&agent(claude_grant()), &Action::Pause).is_allow());
    // Quiet hours without `no_starts` do not block.
    w.settings.quiet_hours.as_mut().unwrap().no_starts = false;
    assert!(w.decide(&user(), &start(pla_job())).is_allow());
    // Outside them, a start goes ahead.
    w.settings.quiet_hours.as_mut().unwrap().no_starts = true;
    w.now = afternoon();
    assert!(w.decide(&user(), &start(pla_job())).is_allow());
}

#[test]
fn check_4_heat_and_move_need_idle_or_paused() {
    let mut w = World::always_ask();
    let actions = [
        Action::Home,
        Action::Move,
        Action::SetTemperature {
            heater: Heater::Bed,
            target_c: 60.0,
        },
    ];
    for state in [
        PrinterState::Printing,
        PrinterState::Busy,
        PrinterState::Offline,
        PrinterState::Preparing,
    ] {
        w.state = state;
        for a in &actions {
            let d = w.decide(&agent(claude_grant()), a);
            assert_eq!((d.check, code(&d)), (Check::Schedule, "printer_not_idle"));
        }
    }
    for state in [
        PrinterState::Idle,
        PrinterState::Paused {
            reason: PauseReason::Runout,
        },
    ] {
        w.state = state;
        for a in &actions {
            assert!(w.decide(&agent(claude_grant()), a).is_allow(), "{a:?}");
        }
    }
}

#[test]
fn check_4_printer_query_needs_idle_or_paused_not_enabled() {
    let mut w = World::always_ask();
    // Observe class, `view` scope: a Limited agent may ask.
    w.install.agent_access = AgentAccess::Limited;
    assert_eq!(Action::Query.class(), ActionClass::Observe);
    assert!(!Action::Query.is_physical());
    assert_eq!(Action::Query.remote_action(), None);
    for state in [
        PrinterState::Printing,
        PrinterState::Busy,
        PrinterState::Offline,
        PrinterState::Preparing,
        PrinterState::Finishing,
    ] {
        w.state = state;
        let d = w.decide(&agent(claude_grant()), &Action::Query);
        assert_eq!((d.check, code(&d)), (Check::Schedule, "printer_not_idle"));
    }
    for state in [
        PrinterState::Idle,
        PrinterState::Paused {
            reason: PauseReason::Runout,
        },
    ] {
        w.state = state;
        assert!(w.decide(&agent(claude_grant()), &Action::Query).is_allow());
    }
    // A disabled printer can still be asked; no allowed remote action is
    // needed.
    w.state = PrinterState::Idle;
    w.settings.identity.enabled = false;
    w.settings.safety.allowed_remote_actions = vec![];
    assert!(w.decide(&agent(claude_grant()), &Action::Query).is_allow());
}

fn heater_off(heater: Heater) -> Action {
    Action::SetTemperature {
        heater,
        target_c: 0.0,
    }
}

/// Every printer state the bridge reports.
fn every_state() -> Vec<PrinterState> {
    let mut states = vec![
        PrinterState::Idle,
        PrinterState::Preparing,
        PrinterState::Printing,
        PrinterState::Finishing,
        PrinterState::Busy,
        PrinterState::Offline,
        PrinterState::Error {
            code: "E1".into(),
            message: "thermal runaway".into(),
        },
    ];
    for reason in [
        PauseReason::Command,
        PauseReason::Runout,
        PauseReason::Thermal,
        PauseReason::Panel,
    ] {
        states.push(PrinterState::Paused { reason });
    }
    states
}

#[test]
fn heater_off_allowed_while_printing() {
    // A target of 0 is stop-direction (layer 1, check 4; gate rule 8): any
    // printer state, for a person and for an agent with `control`.
    let mut w = World::always_ask();
    for state in every_state() {
        w.state = state.clone();
        for heater in [Heater::Nozzle, Heater::Bed, Heater::Chamber] {
            for actor in [
                user(),
                phone(),
                agent(claude_grant()),
                agent(assistant_grant()),
            ] {
                let d = w.decide(&actor, &heater_off(heater));
                assert_eq!(
                    d.grounds(),
                    Some(&Grounds::Permitted),
                    "{state:?} {heater:?} {actor:?}"
                );
            }
        }
    }
    assert!(heater_off(Heater::Bed).is_stop_direction());
    assert!(!heater_off(Heater::Bed).is_physical());
    assert_eq!(heater_off(Heater::Bed).remote_action(), None);

    // Also on a printer that is not enabled, and without `heat` in its
    // allowed remote actions (gate rule 5).
    w.state = PrinterState::Printing;
    w.settings.identity.enabled = false;
    w.settings.safety.allowed_remote_actions = vec![];
    assert!(
        w.decide(&agent(claude_grant()), &heater_off(Heater::Nozzle))
            .is_allow()
    );
    assert!(w.decide(&user(), &heater_off(Heater::Bed)).is_allow());

    // Still a person's, or an agent's under Full: Limited has no `control`.
    let mut limited = w.clone();
    limited.install.agent_access = AgentAccess::Limited;
    let d = limited.decide(&agent(claude_grant()), &heater_off(Heater::Nozzle));
    assert_eq!((d.check, code(&d)), (Check::Scopes, "missing_scope"));
    let unknown = other_printer_id();
    let d = w.decide_on(
        &agent(claude_grant()),
        PrinterRef::NotOnInstall(&unknown),
        &heater_off(Heater::Nozzle),
    );
    assert_eq!(
        (d.check, code(&d)),
        (Check::AllowList, "printer_not_on_install")
    );
    let mut g = claude_grant();
    g.revoked = true;
    assert_eq!(
        code(&w.decide(&agent(g), &heater_off(Heater::Nozzle))),
        "grant_revoked"
    );
    assert_eq!(
        code(&w.decide(&removed_phone(), &heater_off(Heater::Nozzle))),
        "phone_removed"
    );
    assert_eq!(
        code(&w.decide(&Actor::Unauthenticated, &heater_off(Heater::Nozzle))),
        "unauthenticated"
    );
    w.install.kill_switch = true;
    let d = w.decide(&agent(claude_grant()), &heater_off(Heater::Nozzle));
    assert_eq!(code(&d), "suspended_by_kill_switch");
    // A person stops whatever the kill switch says.
    assert!(w.decide(&user(), &heater_off(Heater::Nozzle)).is_allow());
}

#[test]
fn heating_while_printing_still_refused() {
    let mut w = World::always_ask();
    let heat = |heater, target_c| Action::SetTemperature { heater, target_c };
    for state in every_state() {
        let ok = matches!(state, PrinterState::Idle | PrinterState::Paused { .. });
        w.state = state.clone();
        // Any target above 0, however small, is heating.
        for action in [
            heat(Heater::Nozzle, 0.5),
            heat(Heater::Bed, 1.0),
            heat(Heater::Nozzle, 200.0),
            Action::Home,
        ] {
            assert_eq!(action.class(), ActionClass::HeatMove);
            for actor in [user(), agent(claude_grant())] {
                let d = w.decide(&actor, &action);
                if ok {
                    assert!(d.is_allow(), "{state:?} {action:?}");
                } else {
                    assert_eq!(
                        (d.check, code(&d)),
                        (Check::Schedule, "printer_not_idle"),
                        "{state:?} {action:?}"
                    );
                }
            }
        }
    }
    // Heating a printer that is not enabled is refused, and so is heating
    // without `heat` in its allowed remote actions.
    w.state = PrinterState::Idle;
    w.settings.identity.enabled = false;
    assert_eq!(
        code(&w.decide(&user(), &heat(Heater::Bed, 60.0))),
        "printer_disabled"
    );
    w.settings.identity.enabled = true;
    w.settings.safety.allowed_remote_actions = vec![RemoteAction::Move];
    assert_eq!(
        code(&w.decide(&user(), &heat(Heater::Bed, 60.0))),
        "action_not_allowed"
    );
    // Not a number is not "off".
    w.settings.safety.allowed_remote_actions = vec![RemoteAction::Heat];
    w.state = PrinterState::Printing;
    assert_eq!(
        code(&w.decide(&user(), &heat(Heater::Bed, f64::NAN))),
        "printer_not_idle"
    );
}

#[test]
fn check_4_resume_needs_paused() {
    let mut w = World::always_ask();
    w.state = PrinterState::Printing;
    let d = w.decide(
        &agent(claude_grant()),
        &Action::Resume {
            human_approval: None,
        },
    );
    assert_eq!((d.check, code(&d)), (Check::Schedule, "not_paused"));
}

#[test]
fn check_4_start_is_not_refused_for_a_busy_printer() {
    // The queue waits for idle; the token is minted only then (M1-10).
    let mut w = World::always_ask();
    w.state = PrinterState::Printing;
    assert!(w.decide(&user(), &start(pla_job())).is_allow());
}

// ---------------------------------------------------------------- 5. fit

#[test]
fn check_5_fit_action_not_allowed_refused() {
    let mut w = World::always_ask();
    w.settings.safety.allowed_remote_actions = vec![RemoteAction::Camera];
    for (action, remote) in [
        (start(pla_job()), RemoteAction::Start),
        (Action::Home, RemoteAction::Move),
        (
            Action::SetTemperature {
                heater: Heater::Nozzle,
                target_c: 200.0,
            },
            RemoteAction::Heat,
        ),
    ] {
        let d = w.decide(&user(), &action);
        assert_eq!(d.check, Check::Fit);
        assert_eq!(
            d.reason(),
            Some(&Reason::ActionNotAllowed { action: remote })
        );
    }
    w.settings.safety.allowed_remote_actions.clear();
    let d = w.decide(&user(), &Action::Camera);
    assert_eq!((d.check, code(&d)), (Check::Fit, "action_not_allowed"));
    // Stop-direction actions are always allowed, turning a heater off too.
    assert!(w.decide(&agent(claude_grant()), &Action::Pause).is_allow());
    assert!(w.decide(&agent(claude_grant()), &Action::Cancel).is_allow());
    assert!(
        w.decide(&agent(claude_grant()), &heater_off(Heater::Nozzle))
            .is_allow()
    );
}

#[test]
fn check_5_fit_heat_over_cap_refused() {
    let mut w = World::always_ask();
    w.settings.safety.max_bed_c = Some(100);
    let heat = |c| Action::SetTemperature {
        heater: Heater::Bed,
        target_c: c,
    };
    let d = w.decide(&agent(claude_grant()), &heat(105.0));
    assert_eq!(d.check, Check::Fit);
    assert_eq!(
        d.reason().unwrap().to_string(),
        "bed temperature 105 °C is over the 100 °C cap"
    );
    assert_eq!(d.reason().unwrap().limit(), Some("safety.max_bed_c"));
    assert!(w.decide(&agent(claude_grant()), &heat(100.0)).is_allow());
    for bad in [-1.0, f64::NAN, f64::INFINITY] {
        let d = w.decide(&agent(claude_grant()), &heat(bad));
        assert_eq!(code(&d), "invalid_target");
    }
}

#[test]
fn check_5_fit_unknown_cap_refuses_heat_and_start() {
    let mut w = World::always_ask();
    w.settings.machine.max_nozzle_c = None;
    let heat = Action::SetTemperature {
        heater: Heater::Nozzle,
        target_c: 200.0,
    };
    for action in [heat, approved_start(pla_job())] {
        let d = w.decide(&user(), &action);
        assert_eq!(d.check, Check::Fit);
        assert_eq!(
            d.reason(),
            Some(&Reason::CapUnknown {
                heater: Heater::Nozzle
            })
        );
    }
    // Turning a heater off is always within its cap.
    let off = Action::SetTemperature {
        heater: Heater::Nozzle,
        target_c: 0.0,
    };
    assert!(w.decide(&user(), &off).is_allow());
    // No chamber cap exists: chamber heating is refused.
    let chamber = Action::SetTemperature {
        heater: Heater::Chamber,
        target_c: 40.0,
    };
    assert_eq!(code(&w.decide(&user(), &chamber)), "cap_unknown");
}

#[test]
fn check_5_fit_job_over_cap_refused_even_when_approved() {
    let mut w = World::always_ask();
    w.settings.safety.max_nozzle_c = Some(230);
    let d = w.decide(&user(), &approved_start(petg_job()));
    assert_eq!((d.check, code(&d)), (Check::Fit, "over_cap"));
    assert_eq!(
        d.reason().unwrap().to_string(),
        "nozzle temperature 240 °C is over the 230 °C cap"
    );
}

#[test]
fn check_5_fit_job_too_large_or_other_nozzle_refused() {
    let w = World::always_ask();
    let mut job = pla_job();
    job.extents_mm.as_mut().unwrap().z = 300.0;
    let d = w.decide(&user(), &start(job));
    assert_eq!((d.check, code(&d)), (Check::Fit, "too_large"));
    assert_eq!(
        d.reason().unwrap().to_string(),
        "the job is 300 mm in z, over the printer's 250 mm"
    );

    let mut job = pla_job();
    job.nozzle_diameter_mm = Some(0.6);
    let d = w.decide(&user(), &start(job));
    assert_eq!((d.check, code(&d)), (Check::Fit, "nozzle_mismatch"));
}

#[test]
fn check_5_fit_material_not_loaded_needs_human() {
    let w = World::auto(&[claude()]);
    let mut job = petg_job();
    job.bed_c = 70;
    let d = w.decide(&agent(claude_grant()), &start(job.clone()));
    assert_eq!(d.check, Check::Fit);
    assert!(d.is_needs_human());
    assert_eq!(
        d.reason().unwrap().to_string(),
        "PETG is not loaded (loaded: PLA)"
    );
    // A person who saw that can still approve it.
    assert!(matches!(
        w.decide(&agent(claude_grant()), &approved_start(job))
            .grounds(),
        Some(Grounds::Person { .. })
    ));
}

/// Changes the world or the job for one case.
type Tweak = fn(&mut World, &mut crate::JobFacts);

#[test]
fn check_5_fit_unknown_facts_need_human() {
    let w0 = World::auto(&[claude()]);
    let cases: [(Tweak, UnknownFact); 5] = [
        (
            |w, _| w.settings.machine.build_volume_mm = None,
            UnknownFact::PrinterBuildVolume,
        ),
        (
            |w, _| w.settings.machine.nozzle_diameter_mm = None,
            UnknownFact::PrinterNozzle,
        ),
        (
            |w, _| w.settings.materials_loaded.clear(),
            UnknownFact::LoadedMaterial,
        ),
        (|_, j| j.extents_mm = None, UnknownFact::JobSize),
        (|_, j| j.nozzle_diameter_mm = None, UnknownFact::JobNozzle),
    ];
    assert!(
        w0.decide(&agent(claude_grant()), &start(pla_job()))
            .is_allow()
    );
    for (change, fact) in cases {
        let (mut w, mut job) = (w0.clone(), pla_job());
        change(&mut w, &mut job);
        let d = w.decide(&agent(claude_grant()), &start(job));
        assert_eq!(d.check, Check::Fit, "{fact:?}");
        assert!(d.is_needs_human(), "{fact:?}");
        assert_eq!(d.reason(), Some(&Reason::Unknown { fact }));
    }
}

#[test]
fn check_5_fit_detected_build_volume_counts() {
    let mut w = World::always_ask();
    w.settings.capabilities.build_volume_mm = Some(refab_config::BuildVolume {
        x: 220.0,
        y: 220.0,
        z: 40.0,
    });
    let d = w.decide(&user(), &start(pla_job()));
    assert_eq!(code(&d), "too_large", "the smaller of profile and detected");
}

#[test]
fn check_5_fit_raw_gcode_off_refused() {
    let w = World::always_ask();
    // A person's raw G-code needs it on for the printer; an agent never
    // gets that far (no scope covers it, ADR-0059).
    let d = w.decide(&user(), &Action::RawGcode);
    assert_eq!((d.check, code(&d)), (Check::Fit, "raw_gcode_off"));
    let d = w.decide(&agent(claude_grant()), &Action::RawGcode);
    assert_eq!((d.check, code(&d)), (Check::Scopes, "human_only"));
}

// ---------------------------------------------------------------- 6. approval mode

#[test]
fn check_6_approval_mode_always_ask_needs_human() {
    let w = World::always_ask();
    let d = w.decide(&agent(claude_grant()), &start(pla_job()));
    assert_eq!(d.check, Check::ApprovalMode);
    assert_eq!(d.reason(), Some(&Reason::AlwaysAsk));
    assert_eq!(d.reason().unwrap().limit(), Some("approval_mode"));
}

#[test]
fn check_6_approval_mode_person_approval_allows() {
    let w = World::always_ask();
    let d = w.decide(&agent(claude_grant()), &approved_start(pla_job()));
    assert_eq!(d.check, Check::ApprovalMode);
    assert_eq!(
        d.grounds(),
        Some(&Grounds::Person {
            by_user: user_id(),
            at: night(),
            confirm_bed_clear: true,
        })
    );
    // A user's own start is a person's approval.
    let d = w.decide(&user(), &start(pla_job()));
    assert!(matches!(d.grounds(), Some(Grounds::Person { by_user, .. }) if *by_user == user_id()));
}

#[test]
fn check_6_approval_mode_local_opt_in_required() {
    let mut w = World::auto(&[claude()]);
    w.local.allow_auto_approve = false;
    let d = w.decide(&agent(claude_grant()), &start(pla_job()));
    assert_eq!(d.check, Check::ApprovalMode);
    assert_eq!(d.reason(), Some(&Reason::AutoApproveNotAllowedLocally));
}

#[test]
fn check_6_approval_mode_ack_required() {
    let mut w = World::auto(&[claude()]);
    w.settings.auto_approve.bed_clear_ack = None;
    let d = w.decide(&agent(claude_grant()), &start(pla_job()));
    assert_eq!(d.reason(), Some(&Reason::AutoApproveAckMissing));
    assert!(d.is_needs_human());
}

// ---------------------------------------------------------------- order

/// A request that fails every check; fixing them one at a time moves the
/// reported check forward in the spec's order.
#[test]
fn first_failing_check_is_reported() {
    let mut w = World::always_ask();
    // 3: not on this install; 4: disabled; 5: over the cap; 6: always_ask.
    w.settings.identity.enabled = false;
    w.settings.safety.max_bed_c = Some(50);
    let mut g = claude_grant();
    let unknown = other_printer_id();
    // 2: no print scope (Limited, ADR-0059).
    w.install.agent_access = AgentAccess::Limited;
    // 1: revoked.
    g.revoked = true;

    let mut seen = Vec::new();
    let mut d = w.decide(&agent(g.clone()), &start(pla_job()));
    seen.push(d.check);
    assert_eq!((d.check, code(&d)), (Check::Actor, "grant_revoked"));

    g.revoked = false;
    d = w.decide(&agent(g.clone()), &start(pla_job()));
    seen.push(d.check);
    assert_eq!((d.check, code(&d)), (Check::Scopes, "missing_scope"));

    w.install.agent_access = AgentAccess::Full;
    d = w.decide_on(
        &agent(g.clone()),
        PrinterRef::NotOnInstall(&unknown),
        &start(pla_job()),
    );
    seen.push(d.check);
    assert_eq!(
        (d.check, code(&d)),
        (Check::AllowList, "printer_not_on_install")
    );

    d = w.decide(&agent(g.clone()), &start(pla_job()));
    seen.push(d.check);
    assert_eq!((d.check, code(&d)), (Check::Schedule, "printer_disabled"));

    w.settings.identity.enabled = true;
    d = w.decide(&agent(g.clone()), &start(pla_job()));
    seen.push(d.check);
    assert_eq!((d.check, code(&d)), (Check::Fit, "over_cap"));

    w.settings.safety.max_bed_c = None;
    d = w.decide(&agent(g.clone()), &start(pla_job()));
    seen.push(d.check);
    assert_eq!(
        (d.check, code(&d)),
        (Check::ApprovalMode, "approval_required")
    );

    assert_eq!(
        seen,
        Check::ALL.to_vec(),
        "every check, in the spec's order"
    );
    assert!(d.is_needs_human());
}

#[test]
fn record_names_actor_action_printer_and_limit() {
    let w = World::auto(&[claude()]);
    let actor = agent(claude_grant());
    let action = start(petg_job());
    let mut w2 = w.clone();
    load(&mut w2.settings, "PETG");
    let req = crate::Request {
        actor: &actor,
        install: &w2.install,
        printer: PrinterRef::OnInstall(w2.printer()),
        action: &action,
        now: w2.now,
    };
    let d = crate::decide(&req);
    let rec = d.record(&req);
    assert_eq!(rec.actor, ActorRef::Agent(claude()));
    assert_eq!(rec.action, "start");
    assert_eq!(rec.printer, Some(printer_id()));
    assert_eq!(rec.job, Some(job_id()));
    assert_eq!(rec.outcome, "needs_human");
    assert_eq!(rec.check, "approval_mode");
    assert_eq!(rec.code, Some("over_auto_approve_limit"));
    assert_eq!(rec.limit.as_deref(), Some("auto_approve.max_bed_c"));
    assert_eq!(
        rec.reason.as_deref(),
        Some("bed temperature 80 °C is over the 70 °C auto-approve limit")
    );

    // A person is logged as the tray or the phone; an unknown printer is
    // logged by the ID that was asked for.
    let unknown = other_printer_id();
    for (actor, via, shown) in [
        (user(), Via::Tray, format!("{} (tray)", user_id())),
        (
            phone(),
            Via::Phone { removed: false },
            format!("{} (phone)", phone_user_id()),
        ),
    ] {
        let req = crate::Request {
            actor: &actor,
            install: &w.install,
            printer: PrinterRef::NotOnInstall(&unknown),
            action: &Action::View,
            now: w.now,
        };
        let rec = crate::decide(&req).record(&req);
        let user = match &actor {
            Actor::Person { user, .. } => user.clone(),
            _ => unreachable!(),
        };
        assert_eq!(rec.actor, ActorRef::Person { user, via });
        assert_eq!(rec.actor.to_string(), shown);
        assert_eq!(rec.printer, Some(unknown.clone()));
        assert_eq!(rec.code, Some("printer_not_on_install"));
    }
}
