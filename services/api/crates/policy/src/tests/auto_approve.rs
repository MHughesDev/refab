//! M2 auto-approve (ADR-0047; safety policy, "When a start needs no person
//! (M2)"): the policy halves of the server's "Required test cases". The API
//! holds the rest (what ends it, the mint) under the full names.

use refab_config::{ACK_LIFETIME_S, ApprovalMode};

use super::fixtures::*;
use crate::{Check, Grounds, Reason};

/// Claude auto-approved on the Ender 3, PLA loaded, at night: allowed.
fn ready() -> World {
    World::auto(&[claude()])
}

fn allowed(w: &World) -> bool {
    matches!(
        w.decide(&agent(claude_grant()), &start(pla_job()))
            .grounds(),
        Some(Grounds::Standing { .. })
    )
}

#[test]
fn auto_approve_needs_mode_ack_and_tick() {
    assert!(allowed(&ready()));

    // Each missing alone asks a person.
    let mut w = ready();
    w.settings.approval_mode = ApprovalMode::AlwaysAsk;
    let d = w.decide(&agent(claude_grant()), &start(pla_job()));
    assert!(d.is_needs_human());
    assert_eq!(d.reason(), Some(&Reason::AlwaysAsk));

    let mut w = ready();
    w.settings.auto_approve.bed_clear_ack = None;
    let d = w.decide(&agent(claude_grant()), &start(pla_job()));
    assert!(d.is_needs_human());
    assert_eq!(code(&d), "auto_approve_ack_missing");

    let mut w = ready();
    w.local.allow_auto_approve = false;
    let d = w.decide(&agent(claude_grant()), &start(pla_job()));
    assert!(d.is_needs_human());
    assert_eq!(d.check, Check::ApprovalMode);
    assert_eq!(code(&d), "auto_approve_off_on_pc");
    assert_eq!(d.reason().unwrap().limit(), Some("allow_auto_approve"));
}

#[test]
fn auto_approve_agent_not_on_list_needs_human() {
    let w = World::auto(&[chatgpt()]);
    let d = w.decide(&agent(claude_grant()), &start(pla_job()));
    assert!(d.is_needs_human());
    assert_eq!(code(&d), "agent_not_auto_approved");
    assert_eq!(
        d.reason().unwrap().limit(),
        Some("auto_approve.allowed_agents")
    );
    // The listed agent is allowed on the same printer.
    let d = w.decide(&agent(chatgpt_grant()), &start(pla_job()));
    assert!(
        matches!(d.grounds(), Some(Grounds::Standing { limits, .. }) if limits.agent_id == chatgpt())
    );
}

#[test]
fn auto_approve_daily_limit_needs_human() {
    let mut w = ready();
    assert_eq!(w.settings.auto_approve.max_jobs_per_day, 5);
    w.standing_starts = 4;
    assert!(allowed(&w));
    w.standing_starts = 5;
    let d = w.decide(&agent(claude_grant()), &start(pla_job()));
    assert!(d.is_needs_human());
    assert_eq!(code(&d), "daily_limit_reached");
    assert_eq!(
        d.reason().unwrap().to_string(),
        "5 prints started on their own in the last 24 hours; the auto-approve limit is 5"
    );
    assert_eq!(
        d.reason().unwrap().limit(),
        Some("auto_approve.max_jobs_per_day")
    );
    w.settings.auto_approve.max_jobs_per_day = 6;
    assert!(allowed(&w));
    // A person's own start never counts against it.
    w.settings.auto_approve.max_jobs_per_day = 1;
    let d = w.decide(&user(), &start(pla_job()));
    assert!(matches!(d.grounds(), Some(Grounds::Person { .. })));
}

#[test]
fn auto_approve_unknown_estimate_needs_human() {
    let w = ready();
    let job = crate::JobFacts {
        duration_s: None,
        ..pla_job()
    };
    let d = w.decide(&agent(claude_grant()), &start(job.clone()));
    assert!(d.is_needs_human());
    assert_eq!(code(&d), "duration_over_limit");
    assert_eq!(d.reason(), Some(&Reason::DurationUnknown));
    // Even with no duration limit of the person's own: the cap is
    // `safety.max_job_duration_s`, and an unknown time is not within it.
    let mut w = ready();
    w.settings.auto_approve.max_duration_s = None;
    let d = w.decide(&agent(claude_grant()), &start(job));
    assert_eq!(code(&d), "duration_over_limit");
}

#[test]
fn auto_approve_ack_lasts_seven_days_policy() {
    let mut w = ready();
    let given = w.settings.auto_approve.bed_clear_ack.clone().unwrap().at;
    w.settings.auto_approve.allowed_hours = None;
    w.now = given.checked_add_seconds(ACK_LIFETIME_S - 1).unwrap();
    assert!(allowed(&w));
    w.now = given.checked_add_seconds(ACK_LIFETIME_S).unwrap();
    let d = w.decide(&agent(claude_grant()), &start(pla_job()));
    assert!(d.is_needs_human());
    assert_eq!(
        d.reason(),
        Some(&Reason::AutoApproveAckExpired { at: given })
    );
    // A renewal (a new `at`) restarts the seven days.
    w.settings.auto_approve.bed_clear_ack.as_mut().unwrap().at = w.now;
    assert!(allowed(&w));
    // An acknowledgment dated in the future does not hold.
    w.settings.auto_approve.bed_clear_ack.as_mut().unwrap().at =
        w.now.checked_add_seconds(60).unwrap();
    assert!(!allowed(&w));
}

#[test]
fn person_job_under_auto_approve_still_confirms_bed_clear_policy() {
    let mut w = ready();
    w.settings.safety.require_bed_clear = true;
    for person in people() {
        let d = w.decide(&person, &start(pla_job()));
        assert!(
            matches!(
                d.grounds(),
                Some(Grounds::Person {
                    confirm_bed_clear: true,
                    ..
                })
            ),
            "{d:?}"
        );
    }
}

/// The reason codes the spec names for checks 3–8.
#[test]
fn auto_approve_reason_codes_match_the_spec() {
    let mut w = ready();
    w.settings.auto_approve.materials = vec!["PETG".into()];
    assert_eq!(
        code(&w.decide(&agent(claude_grant()), &start(pla_job()))),
        "material_not_auto_approved"
    );
    let mut w = ready();
    w.settings.auto_approve.max_bed_c = Some(50);
    assert_eq!(
        code(&w.decide(&agent(claude_grant()), &start(pla_job()))),
        "over_auto_approve_limit"
    );
    let mut w = ready();
    w.settings.auto_approve.max_duration_s = Some(3600);
    assert_eq!(
        code(&w.decide(&agent(claude_grant()), &start(pla_job()))),
        "duration_over_limit"
    );
    let mut w = ready();
    w.now = afternoon();
    assert_eq!(
        code(&w.decide(&agent(claude_grant()), &start(pla_job()))),
        "outside_allowed_hours"
    );
    let d = crate::confirm_setup_values(
        ready().decide(&agent(claude_grant()), &start(pla_job())),
        &["materials_loaded"],
    );
    assert_eq!(code(&d), "unconfirmed_setup_value");
}
