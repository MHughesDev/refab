//! M2 auto-approve at the bridge (ADR-0047; gate rule 7, "From M2"): the
//! gate's own checks of a `standing` token, each against what the bridge
//! itself holds. The bridge core's tests cover how the records are kept
//! (each interruption kind, the count on disk, an unreadable store).

use refab_protocol::RejectReason;
use refab_protocol::token::Approval;

use super::*;

/// Auto-approve on (cloud mode, acknowledgment a day old, this agent) and
/// the local tick on: a standing start is accepted.
fn auto() -> World {
    let mut w = World::new();
    w.enable_auto_approve();
    w
}

#[track_caller]
fn assert_refused_locally(v: &Verdict) {
    assert_rejected(
        v,
        Rule::BedClear,
        RejectReason::AutoApproveNotAllowedLocally,
    );
    assert!(!v.reason().unwrap().is_retryable());
}

#[test]
fn standing_token_fixture_is_accepted() {
    let mut w = auto();
    let mut gate = World::gate();
    let cmd = w.standing_start();
    assert_accepted(&w.check(&mut gate, &cmd));
}

#[test]
fn standing_token_ack_not_synced_rejected() {
    // The last config.sync carries no acknowledgment (it is kept only while
    // the mode is on, so the mode is off too).
    let mut w = auto();
    let mut gate = World::gate();
    w.set_printer(|p| {
        p.auto_approve.bed_clear_ack = None;
        p.approval_mode = ApprovalMode::AlwaysAsk;
    });
    let cmd = w.standing_start();
    assert_rejected(
        &w.check(&mut gate, &cmd),
        Rule::BedClear,
        RejectReason::AutoApproveNotAllowedLocally,
    );

    // The token names another person.
    let mut w = auto();
    let mut claims = w.standing_claims();
    if let Approval::Standing { ack_by_user, .. } = &mut claims.approval {
        *ack_by_user = UserId::parse(&format!("usr_{}", ulid(99))).unwrap();
    }
    claims.bed_clear = None;
    let token = w.mint(claims);
    let cmd = w.start_with(token);
    assert_refused_locally(&w.check(&mut gate, &cmd));

    // The token names another time (an older acknowledgment).
    let mut w = auto();
    let mut claims = w.standing_claims();
    if let Approval::Standing { ack_at, .. } = &mut claims.approval {
        *ack_at = at(-2 * 86_400);
    }
    claims.bed_clear = None;
    let token = w.mint(claims);
    let cmd = w.start_with(token);
    assert_refused_locally(&w.check(&mut gate, &cmd));
}

#[test]
fn standing_token_ack_older_than_seven_days_rejected() {
    let seven_days = 7 * 86_400;
    // Synced and in the token alike, given 7 days minus a second ago: holds.
    let mut w = auto();
    let mut gate = World::gate();
    let given = w.now.checked_add_seconds(-(seven_days - 1)).unwrap();
    set_ack_at(&mut w, given);
    let cmd = standing_start_with_ack(&mut w, given);
    assert_accepted(&w.check(&mut gate, &cmd));

    // Exactly 7 days old by the bridge's clock: refused.
    let mut w = auto();
    let given = w.now.checked_add_seconds(-seven_days).unwrap();
    set_ack_at(&mut w, given);
    let cmd = standing_start_with_ack(&mut w, given);
    assert_refused_locally(&w.check(&mut gate, &cmd));

    // The hub offset counts: the bridge clock says 6 days 23 h, hub time 7 days.
    let mut w = auto();
    let given = w.now.checked_add_seconds(-(seven_days - 10)).unwrap();
    set_ack_at(&mut w, given);
    w.offset = Some(20);
    let cmd = standing_start_with_ack(&mut w, given);
    assert_refused_locally(&w.check(&mut gate, &cmd));
}

/// Hub time at the bridge is an estimate (rule 3: within 30 s), so an
/// acknowledgment written a moment ago can look a little in the future:
/// it holds up to 30 s ahead, and not beyond.
#[test]
fn standing_token_fresh_ack_holds_within_clock_offset() {
    let mut gate = World::gate();
    for (ahead, holds) in [(1, true), (30, true), (31, false), (3600, false)] {
        let mut w = auto();
        let given = w.now.checked_add_seconds(ahead).unwrap();
        set_ack_at(&mut w, given);
        let cmd = standing_start_with_ack(&mut w, given);
        let v = w.check(&mut gate, &cmd);
        if holds {
            assert_accepted(&v);
        } else {
            assert_refused_locally(&v);
        }
    }
}

fn set_ack_at(w: &mut World, given: Timestamp) {
    w.set_printer(|p| p.auto_approve.bed_clear_ack.as_mut().unwrap().at = given);
}

fn standing_start_with_ack(w: &mut World, given: Timestamp) -> Command {
    let mut claims = w.standing_claims();
    if let Approval::Standing { ack_at, .. } = &mut claims.approval {
        *ack_at = given;
    }
    claims.bed_clear = Some(BedClear::StandingAck {
        by_user: w.user.clone(),
        at: given,
    });
    let token = w.mint(claims);
    w.start_with(token)
}

#[test]
fn standing_token_ack_before_last_interruption_rejected() {
    // The acknowledgment (a day ago) is older than an interruption an hour
    // ago: refused.
    let mut w = auto();
    let mut gate = World::gate();
    w.standing.interrupted_at = Some(at(-3600));
    let cmd = w.standing_start();
    assert_refused_locally(&w.check(&mut gate, &cmd));

    // At the same second: refused (it must be after).
    let mut w = auto();
    w.standing.interrupted_at = Some(at(-86_400));
    let cmd = w.standing_start();
    assert_refused_locally(&w.check(&mut gate, &cmd));

    // An unreadable record is passed as an interruption at the bridge's
    // start (the core's half): an acknowledgment from before it is refused.
    let mut w = auto();
    w.standing.interrupted_at = Some(at(-60));
    let cmd = w.standing_start();
    assert_refused_locally(&w.check(&mut gate, &cmd));

    // An interruption before the acknowledgment: accepted.
    let mut w = auto();
    w.standing.interrupted_at = Some(at(-2 * 86_400));
    let cmd = w.standing_start();
    assert_accepted(&w.check(&mut gate, &cmd));
}

#[test]
fn standing_token_agent_not_synced_rejected() {
    let mut w = auto();
    let mut gate = World::gate();
    let other = AgentId::parse(&format!("agt_{}", ulid(77))).unwrap();
    w.set_printer(|p| p.auto_approve.allowed_agents = vec![other]);
    let cmd = w.standing_start();
    assert_refused_locally(&w.check(&mut gate, &cmd));
}

#[test]
fn standing_token_lifetime_over_120s_rejected() {
    // A token minted by a key the bridge pins, with a 121 s life (as a
    // wrong server could, signing directly): `token_invalid`, final.
    let mut w = auto();
    let mut gate = World::gate();
    let mut claims = w.standing_claims();
    claims.expires_at = claims.issued_at.checked_add_seconds(121).unwrap();
    let token = mint_unchecked(&w, claims);
    let cmd = w.start_with(token);
    let v = w.check(&mut gate, &cmd);
    assert_rejected(&v, Rule::Token, RejectReason::TokenInvalid);
    assert!(!v.reason().unwrap().is_retryable());

    // 120 s exactly is accepted.
    let mut w = auto();
    let claims = w.standing_claims();
    assert_eq!(claims.lifetime_secs(), 120);
    let token = w.mint(claims);
    let cmd = w.start_with(token);
    assert_accepted(&w.check(&mut gate, &cmd));

    // A human token may still live up to 600 s.
    let mut w = auto();
    let mut claims = w.human_claims();
    claims.expires_at = claims.issued_at.checked_add_seconds(600).unwrap();
    let token = w.mint(claims);
    let cmd = w.start_with(token);
    assert_accepted(&w.check(&mut gate, &cmd));
}

/// A standing token signed with a 121 s life. `ApprovalToken::mint` refuses
/// it, so this builds the wire form a wrong server would send: the claims'
/// canonical bytes signed with the same test-only key (`[7; 32]`).
fn mint_unchecked(w: &World, claims: ApprovalClaims) -> ApprovalToken {
    use ed25519_dalek::Signer;
    let mut human = claims.clone();
    human.approval = Approval::Human {
        by_user: w.user.clone(),
        at: w.now,
    };
    human.bed_clear = None;
    let template = ApprovalToken::mint(human, &w.signer).unwrap();
    let sig = ed25519_dalek::SigningKey::from_bytes(&[7; 32]).sign(&claims.canonical_bytes());
    let hex: String = sig.to_bytes().iter().map(|b| format!("{b:02x}")).collect();
    let mut wire = serde_json::to_value(&template).unwrap();
    wire["claims"] = serde_json::to_value(&claims).unwrap();
    wire["sig"] = serde_json::Value::String(hex);
    serde_json::from_value(wire).unwrap()
}

#[test]
fn standing_token_daily_limit_rejected() {
    let mut w = auto();
    let mut gate = World::gate();
    assert_eq!(w.printer.auto_approve.max_jobs_per_day, 5);
    w.standing.standing_starts_24h = Some(4);
    let cmd = w.standing_start();
    assert_accepted(&w.check(&mut gate, &cmd));

    let mut w = auto();
    w.standing.standing_starts_24h = Some(5);
    let cmd = w.standing_start();
    assert_refused_locally(&w.check(&mut gate, &cmd));

    // The synced limit, not the token, decides.
    let mut w = auto();
    w.set_printer(|p| p.auto_approve.max_jobs_per_day = 2);
    w.standing.standing_starts_24h = Some(2);
    let cmd = w.standing_start();
    assert_refused_locally(&w.check(&mut gate, &cmd));

    // A count that cannot be read refuses.
    let mut w = auto();
    w.standing.standing_starts_24h = None;
    let cmd = w.standing_start();
    assert_refused_locally(&w.check(&mut gate, &cmd));
}

#[test]
fn human_token_unaffected_by_auto_approve_checks() {
    // Every auto-approve record that would refuse a standing token: a human
    // token with its per-print bed-clear still starts.
    let mut w = auto();
    let mut gate = World::gate();
    w.set_printer(|p| {
        p.auto_approve.bed_clear_ack = None;
        p.approval_mode = ApprovalMode::AlwaysAsk;
        p.auto_approve.allowed_agents.clear();
        p.auto_approve.max_jobs_per_day = 1;
    });
    w.local.allow_auto_approve = false;
    w.standing = StandingRecords {
        interrupted_at: Some(at(-1)),
        standing_starts_24h: None,
    };
    let cmd = w.start();
    assert_accepted(&w.check(&mut gate, &cmd));

    // Under auto-approve too: a person's own job keeps its per-print
    // bed-clear, and without it is refused as always.
    let mut w = auto();
    let mut claims = w.human_claims();
    claims.bed_clear = None;
    let token = w.mint(claims);
    let cmd = w.start_with(token);
    assert_rejected(
        &w.check(&mut gate, &cmd),
        Rule::BedClear,
        RejectReason::TokenInvalid,
    );
}
