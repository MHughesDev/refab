//! The default rule of every action class (safety policy, "Action classes"),
//! on a printer with default settings.

use refab_config::AgentAccess;
use refab_protocol::events::{Heater, PauseReason, PrinterState};

use super::fixtures::*;
use crate::{Action, ActionClass, Check, Grounds, HumanApproval, Reason};

#[test]
fn defaults_observe_and_prepare_allowed_for_scopes() {
    let w = World::always_ask();
    for action in [
        Action::View,
        Action::Camera,
        Action::Design,
        Action::Prepare,
    ] {
        assert!(matches!(
            action.class(),
            ActionClass::Observe | ActionClass::Prepare
        ));
        let d = w.decide(&agent(claude_grant()), &action);
        assert_eq!(d.grounds(), Some(&Grounds::Permitted), "{action:?}");
        // Both levels give these scopes (ADR-0059): Limited allows them too.
        let mut limited = w.clone();
        limited.install.agent_access = AgentAccess::Limited;
        let d = limited.decide(&agent(claude_grant()), &action);
        assert_eq!(d.grounds(), Some(&Grounds::Permitted), "{action:?}");
    }
}

#[test]
fn defaults_start_needs_human_under_always_ask() {
    let w = World::always_ask();
    for g in [claude_grant(), chatgpt_grant(), assistant_grant()] {
        let d = w.decide(&agent(g), &start(pla_job()));
        assert!(d.is_needs_human());
        assert_eq!(d.reason(), Some(&Reason::AlwaysAsk));
        assert!(d.grounds().is_none(), "no token without a person");
    }
}

#[test]
fn defaults_control_allowed() {
    let mut w = World::always_ask();
    for state in [
        PrinterState::Printing,
        PrinterState::Paused {
            reason: PauseReason::Runout,
        },
        PrinterState::Busy,
    ] {
        w.state = state;
        for action in [Action::Pause, Action::Cancel] {
            assert_eq!(action.class(), ActionClass::Control);
            let d = w.decide(&agent(claude_grant()), &action);
            assert_eq!(d.grounds(), Some(&Grounds::Permitted));
        }
    }
}

#[test]
fn defaults_resume_after_plain_pause_follows_control() {
    let mut w = World::always_ask();
    w.state = PrinterState::Paused {
        reason: PauseReason::Command,
    };
    let resume = Action::Resume {
        human_approval: None,
    };
    assert!(w.decide(&agent(claude_grant()), &resume).is_allow());
    // Limited has no `control` (ADR-0059).
    let mut limited = w.clone();
    limited.install.agent_access = AgentAccess::Limited;
    assert_eq!(
        code(&limited.decide(&agent(claude_grant()), &resume)),
        "missing_scope"
    );
}

#[test]
fn defaults_resume_after_a_fault_always_needs_human() {
    let reasons = [
        PauseReason::Runout,
        PauseReason::Thermal,
        PauseReason::Error,
        PauseReason::FailedPrint,
        PauseReason::Interrupted,
        PauseReason::Panel,
    ];
    for mut w in [World::always_ask(), World::auto(&[claude()])] {
        for reason in reasons {
            w.state = PrinterState::Paused { reason };
            let d = w.decide(
                &agent(claude_grant()),
                &Action::Resume {
                    human_approval: None,
                },
            );
            assert_eq!(d.check, Check::ApprovalMode);
            assert_eq!(d.reason(), Some(&Reason::FaultResume { reason }));
            // With the person's tap, allowed with a `human` approval.
            let d = w.decide(
                &agent(claude_grant()),
                &Action::Resume {
                    human_approval: Some(HumanApproval {
                        by_user: user_id(),
                        at: night(),
                    }),
                },
            );
            assert!(matches!(d.grounds(), Some(Grounds::Person { .. })));
        }
    }
}

#[test]
fn defaults_heat_move_need_idle_or_paused_and_caps() {
    let mut w = World::always_ask();
    let heat = |c| Action::SetTemperature {
        heater: Heater::Nozzle,
        target_c: c,
    };
    assert_eq!(heat(1.0).class(), ActionClass::HeatMove);
    assert!(w.decide(&agent(claude_grant()), &heat(200.0)).is_allow());
    assert!(w.decide(&agent(claude_grant()), &Action::Home).is_allow());
    // Default cap: the printer's max (260 °C).
    assert_eq!(
        code(&w.decide(&agent(claude_grant()), &heat(261.0))),
        "over_cap"
    );
    w.state = PrinterState::Printing;
    assert_eq!(
        code(&w.decide(&agent(claude_grant()), &heat(200.0))),
        "printer_not_idle"
    );
    assert_eq!(
        code(&w.decide(&agent(claude_grant()), &Action::Move)),
        "printer_not_idle"
    );
}

#[test]
fn defaults_raw_gcode_off() {
    let mut w = World::always_ask();
    assert_eq!(Action::RawGcode.class(), ActionClass::RawGcode);
    // No agent, the Assistant included, sends raw G-code at any level
    // (ADR-0059: no scope covers it).
    for g in [assistant_grant(), claude_grant()] {
        assert_eq!(code(&w.decide(&agent(g), &Action::RawGcode)), "human_only");
    }
    // For the user, the printer's switch is off.
    assert_eq!(code(&w.decide(&user(), &Action::RawGcode)), "raw_gcode_off");
    // The user's opt-in for this printer turns it on, for the user only.
    w.settings.safety.raw_gcode_allowed = true;
    assert!(w.decide(&user(), &Action::RawGcode).is_allow());
    assert_eq!(
        code(&w.decide(&agent(claude_grant()), &Action::RawGcode)),
        "human_only"
    );
}
