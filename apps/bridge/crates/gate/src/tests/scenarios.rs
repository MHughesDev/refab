//! The bridge-layer scenario tests of the safety policy's "Required test
//! cases" (S7, S7 scan, S7/ADR-0023, S8, S9, S11), under their exact names.

use super::*;
use refab_protocol::AckStatus;

/// S7: valid standing token, local opt-in ticked, printer busy or cooling →
/// `printer_not_idle`, retryable.
#[test]
fn standing_token_printer_not_idle_rejected_retryable() {
    let mut w = World::new();
    let mut gate = World::gate();
    w.enable_auto_approve();
    for state in [
        PrinterState::Busy,
        PrinterState::Finishing,
        PrinterState::Printing,
    ] {
        w.state = Some(state);
        let cmd = w.standing_start();
        let v = w.check(&mut gate, &cmd);
        assert_rejected(&v, Rule::PrinterState, RejectReason::PrinterNotIdle);
        assert!(v.reason().unwrap().is_retryable());
    }
    // The retry is a new command with a new token, and passes once idle.
    w.state = Some(PrinterState::Idle);
    let retry = w.standing_start();
    assert_accepted(&w.check(&mut gate, &retry));
}

/// S7 scan: the file contains `M500` → `gcode_scan`, final.
#[test]
fn standing_token_gcode_scan_violation_rejected_final() {
    let mut w = World::new();
    let mut gate = World::gate();
    w.enable_auto_approve();
    w.set_file("M140 S60\nM104 S200\nG28\nM500\nG1 X10\n");
    let cmd = w.standing_start();
    let v = w.check(&mut gate, &cmd);
    assert_rejected(&v, Rule::GcodeScan, RejectReason::GcodeScan);
    assert!(!v.reason().unwrap().is_retryable());
    assert!(v.detail().unwrap().contains("M500"), "{v}");
}

/// S7 / ADR-0023: a standing token without the local opt-in.
#[test]
fn standing_token_without_local_opt_in_rejected() {
    let mut w = World::new();
    let mut gate = World::gate();
    w.enable_auto_approve();
    w.local.allow_auto_approve = false;
    let cmd = w.standing_start();
    let v = w.check(&mut gate, &cmd);
    assert_rejected(
        &v,
        Rule::BedClear,
        RejectReason::AutoApproveNotAllowedLocally,
    );
    assert!(!v.reason().unwrap().is_retryable());
}

/// S7 / ADR-0023: the file's temperatures over the token's limits (230/90),
/// though within the printer's caps (250/100).
#[test]
fn standing_token_file_temps_over_token_limits_rejected() {
    for file in [
        "M104 S235\nG28\n",
        "M140 S95\nG28\n",
        "M109 R231\n",
        "M190 S91\n",
    ] {
        let mut w = World::new();
        let mut gate = World::gate();
        w.enable_auto_approve();
        w.set_file(file);
        let cmd = w.standing_start();
        assert_rejected(
            &w.check(&mut gate, &cmd),
            Rule::GcodeScan,
            RejectReason::GcodeScan,
        );
        // The same file under a human token is within the caps.
        let cmd = w.start();
        assert_accepted(&w.check(&mut gate, &cmd));
    }
}

/// Rule 10: the bridge's own auto-approve limits from the last config.sync
/// (here 220/80) apply too, so a token minted with looser limits (230/90) is
/// still caught.
#[test]
fn standing_token_file_temps_over_synced_auto_approve_limits_rejected() {
    for (file, ok) in [
        ("M104 S220\nM140 S80\nG28\n", true),
        ("M104 S225\nG28\n", false),
        ("M140 S85\nG28\n", false),
        ("M109 R221\n", false),
        ("M190 S81\n", false),
    ] {
        let mut w = World::new();
        let mut gate = World::gate();
        w.enable_auto_approve();
        w.set_printer(|p| {
            p.auto_approve.max_nozzle_c = Some(220);
            p.auto_approve.max_bed_c = Some(80);
        });
        w.set_file(file);
        let cmd = w.standing_start();
        let v = w.check(&mut gate, &cmd);
        if ok {
            assert_accepted(&v);
        } else {
            assert_rejected(&v, Rule::GcodeScan, RejectReason::GcodeScan);
            // A human token is held to the caps only.
            let cmd = w.start();
            assert_accepted(&w.check(&mut gate, &cmd));
        }
    }
}

/// S8: after a runout pause, `job.resume` with a standing token, or none, is
/// rejected; with a human token it passes.
#[test]
fn fault_pause_resume_without_human_token_rejected() {
    let mut w = World::new();
    let mut gate = World::gate();
    w.enable_auto_approve();
    w.fault_pause(PauseReason::Runout);

    let cmd = w.resume(None);
    assert_eq!(
        w.check(&mut gate, &cmd).reason(),
        Some(RejectReason::TokenInvalid)
    );

    let mut claims = w.standing_claims();
    claims.bed_clear = None;
    let token = w.mint(claims);
    let cmd = w.resume(Some(token));
    assert_eq!(
        w.check(&mut gate, &cmd).reason(),
        Some(RejectReason::TokenInvalid)
    );

    let token = w.human_resume_token();
    let cmd = w.resume(Some(token));
    assert_accepted(&w.check(&mut gate, &cmd));
}

/// S9: commands that waited out an outage arrive after the reconnect,
/// expired.
#[test]
fn expired_commands_after_reconnect_rejected() {
    let mut w = World::new();
    let mut gate = World::gate();
    // Sent before a 5-minute outage, each with the default 60 s lifetime.
    let queued = [
        w.start(),
        w.heat(Heater::Nozzle, 200.0),
        w.home(),
        w.cancel(),
        w.estop(),
    ];
    w.now = at(300);
    for cmd in &queued {
        assert_status(&w.check(&mut gate, cmd), AckStatus::Expired);
    }
    // Even with the clock not yet re-measured after the reconnect.
    w.offset = None;
    let body = CommandBody::JobCancel(JobRef { job_id: w.job_id() });
    let late = w.cmd_at(body, at(0), at(60));
    assert_status(&w.check(&mut gate, &late), AckStatus::Expired);
}

/// S9: a command delivered again after the reconnect is a duplicate, even
/// across a bridge restart.
#[test]
fn duplicate_after_reconnect_rejected() {
    let mut w = World::new();
    let mut gate = World::gate();
    let start = w.start();
    let heat = w.heat(Heater::Bed, 60.0);
    let cancel = w.cancel();
    for cmd in [&start, &heat, &cancel] {
        assert_accepted(&w.check(&mut gate, cmd));
    }
    // The link drops and comes back 20 s later; the same messages arrive again.
    w.now = at(20);
    for cmd in [&start, &heat, &cancel] {
        assert_status(&w.check(&mut gate, cmd), AckStatus::Duplicate);
    }

    // Across a restart with the file store.
    let dir = crate::dedupe::test_dirs::fresh("reconnect");
    let path = dir.join("dedupe.txt");
    w.now = at(0);
    let (store, start_state) = crate::FileStore::open(&path, w.now);
    let mut gate = Gate::new(store, start_state, at(-60));
    let home = w.home();
    assert_accepted(&w.check(&mut gate, &home));
    drop(gate);
    w.now = at(30);
    let (store, start_state) = crate::FileStore::open(&path, w.now);
    assert_eq!(start_state, StoreStart::Loaded);
    let mut gate = Gate::new(store, start_state, at(25));
    assert_status(&w.check(&mut gate, &home), AckStatus::Duplicate);
    let _ = std::fs::remove_dir_all(dir);
}

/// S9: a USB print interrupted by a bridge restart or sleep is a fault
/// pause, so resuming it needs a person.
#[test]
fn interrupted_usb_print_is_fault_pause() {
    assert!(PauseReason::Interrupted.is_fault());
    let mut w = World::new();
    let mut gate = World::gate();
    w.enable_auto_approve();
    w.fault_pause(PauseReason::Interrupted);
    let cmd = w.resume(None);
    assert_eq!(
        w.check(&mut gate, &cmd).reason(),
        Some(RejectReason::TokenInvalid)
    );
    let mut claims = w.standing_claims();
    claims.bed_clear = None;
    let token = w.mint(claims);
    let cmd = w.resume(Some(token));
    assert_eq!(
        w.check(&mut gate, &cmd).reason(),
        Some(RejectReason::TokenInvalid)
    );
    let token = w.human_resume_token();
    let cmd = w.resume(Some(token));
    assert_accepted(&w.check(&mut gate, &cmd));
}

/// S11: after the kill switch turns auto-approve off, the cloud's mode in
/// `config.sync` is `always_ask`, so a standing token is refused even with
/// the local opt-in ticked.
#[test]
fn after_auto_approve_off_standing_token_rejected() {
    let mut w = World::new();
    let mut gate = World::gate();
    w.enable_auto_approve();
    let before = w.standing_start();
    assert_accepted(&w.check(&mut gate, &before));
    // Kill switch: auto-approve off everywhere, acknowledgment cleared.
    w.set_printer(|p| {
        p.approval_mode = ApprovalMode::AlwaysAsk;
        p.auto_approve.bed_clear_ack = None;
    });
    assert!(w.local.allow_auto_approve);
    let after = w.standing_start();
    assert_rejected(
        &w.check(&mut gate, &after),
        Rule::BedClear,
        RejectReason::AutoApproveNotAllowedLocally,
    );
}
