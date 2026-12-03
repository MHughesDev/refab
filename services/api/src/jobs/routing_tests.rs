//! The router's rules, one by one (safety policy, "Tests", M2 routing):
//! pure, on hand-built printers.

use refab_config::{
    ApprovalMode, BuildVolume, ClockTime, LoadedMaterial, QueueAccept, QuietHours, ResolvedPrinter,
    TimeWindow,
};
use refab_protocol::events::{PauseReason, PrinterState};
use refab_protocol::{PrinterId, Sha256Hex};

use super::*;

fn id(n: u8) -> PrinterId {
    PrinterId::parse(&format!("prn_01JD7X8K3M5N6P7Q8R9S0T00{n:02}")).unwrap()
}

fn hash(c: char) -> Sha256Hex {
    Sha256Hex::parse(&c.to_string().repeat(64)).unwrap()
}

fn hm(h: u16, m: u16) -> ClockTime {
    ClockTime::new(h, m).unwrap()
}

/// An Ender 3: 220×220×250 mm, 0.4 mm nozzle, PLA loaded, caps 260/110 °C.
fn ender3() -> ResolvedPrinter {
    let mut p = ResolvedPrinter::default();
    p.machine.build_volume_mm = Some(BuildVolume {
        x: 220.0,
        y: 220.0,
        z: 250.0,
    });
    p.machine.nozzle_diameter_mm = Some(0.4);
    p.machine.max_nozzle_c = Some(260);
    p.machine.max_bed_c = Some(110);
    p.materials_loaded = vec![LoadedMaterial {
        slot: 0,
        material: "PLA".into(),
        color: None,
        brand: None,
        remaining_g: None,
    }];
    p
}

/// One printer's inputs, owned.
#[derive(Clone)]
struct P {
    id: PrinterId,
    name: String,
    settings: ResolvedPrinter,
    state: PrinterState,
    online: bool,
    held: bool,
    allowed: bool,
    ahead: u32,
    last: Option<i64>,
    profile: Option<Sha256Hex>,
}

fn printer(n: u8) -> P {
    P {
        id: id(n),
        name: format!("Printer {n}"),
        settings: ender3(),
        state: PrinterState::Idle,
        online: true,
        held: false,
        allowed: true,
        ahead: 0,
        last: None,
        profile: Some(hash('a')),
    }
}

fn inputs(ps: &[P]) -> Vec<PrinterIn<'_>> {
    ps.iter()
        .map(|p| PrinterIn {
            printer_id: &p.id,
            name: &p.name,
            settings: &p.settings,
            state: &p.state,
            bridge_online: p.online,
            identity_held: p.held,
            allowed: p.allowed,
            jobs_ahead: p.ahead,
            last_finished_at: p.last,
            profile_sha256: p.profile.clone(),
        })
        .collect()
}

fn model() -> JobAsk {
    JobAsk::Model {
        material: None,
        size_mm: Some([100.0, 100.0, 50.0]),
    }
}

fn sliced() -> JobAsk {
    JobAsk::Sliced {
        material: "PLA".into(),
        nozzle_c: 210,
        bed_c: 60,
        extents_mm: Some([100.0, 100.0, 50.0]),
        nozzle_diameter_mm: Some(0.4),
        profile_sha256: Some(hash('a')),
        own_printer: id(1),
    }
}

fn ask(job: &JobAsk) -> Ask<'_> {
    Ask {
        job,
        queued_by_person: false,
        exclude: None,
        kill_switch: false,
        local_time: Some(hm(12, 0)),
    }
}

fn pick(job: &JobAsk, ps: &[P]) -> Route {
    route(&ask(job), &inputs(ps))
}

#[test]
fn routing_best_is_deterministic() {
    let job = model();
    // The same state picks the same printer, whatever the input order.
    let ps = vec![printer(3), printer(1), printer(2)];
    let first = pick(&job, &ps);
    for _ in 0..5 {
        assert_eq!(pick(&job, &ps), first);
    }
    let mut reversed = ps.clone();
    reversed.reverse();
    assert_eq!(pick(&job, &reversed), first);
    // All else equal: the printer ID, ascending (the oldest printer).
    assert_eq!(first.printer_id, Some(id(1)));
    let order: Vec<_> = first
        .candidates
        .iter()
        .map(|c| c.printer_id.clone())
        .collect();
    assert_eq!(order, vec![id(1), id(2), id(3)]);

    // 1. Fewest jobs ahead wins over everything below it.
    let mut ps = vec![printer(1), printer(2)];
    ps[0].ahead = 2;
    ps[0].last = None;
    ps[1].ahead = 1;
    ps[1].last = Some(9_999);
    assert_eq!(pick(&job, &ps).printer_id, Some(id(2)));

    // 2. Can start now: a printer outside its schedule comes after.
    let mut ps = vec![printer(1), printer(2)];
    ps[0].settings.queue.schedule = Some(TimeWindow {
        start: hm(20, 0),
        end: hm(6, 0),
    });
    let r = pick(&job, &ps);
    assert_eq!(r.printer_id, Some(id(2)));
    assert!(!r.candidates[1].can_start_now && r.candidates[1].eligible);
    // ... and quiet hours with no starts count the same.
    let mut ps = vec![printer(1), printer(2)];
    ps[0].settings.quiet_hours = Some(QuietHours {
        start: hm(11, 0),
        end: hm(13, 0),
        no_starts: true,
        no_notifications: false,
    });
    assert_eq!(pick(&job, &ps).printer_id, Some(id(2)));
    // An unknown local time cannot hold a schedule.
    let mut ps = vec![printer(1), printer(2)];
    ps[0].settings.queue.schedule = Some(TimeWindow {
        start: hm(0, 0),
        end: hm(23, 59),
    });
    let mut a = ask(&job);
    a.local_time = None;
    assert_eq!(route(&a, &inputs(&ps)).printer_id, Some(id(2)));

    // 3. Least recently used: never used first, then the oldest finish.
    let mut ps = vec![printer(1), printer(2), printer(3)];
    ps[0].last = Some(500);
    ps[1].last = Some(100);
    ps[2].last = None;
    let order: Vec<_> = pick(&job, &ps)
        .candidates
        .iter()
        .map(|c| c.printer_id.clone())
        .collect();
    assert_eq!(order, vec![id(3), id(2), id(1)]);

    // 4. The printer ID breaks the last tie (above).
}

/// Each hard constraint, one case each, with its reason.
#[test]
fn routing_hard_constraints_exclude_printer() {
    type Case = (&'static str, JobAsk, fn(&mut P));
    let cases: Vec<Case> = vec![
        ("disabled", model(), |p| p.settings.identity.enabled = false),
        ("offline", model(), |p| p.online = false),
        ("offline", model(), |p| p.state = PrinterState::Offline),
        ("needs_person", model(), |p| p.held = true),
        ("error", model(), |p| {
            p.state = PrinterState::Error {
                code: "thermal".into(),
                message: "heater".into(),
            }
        }),
        ("needs_person", model(), |p| {
            p.state = PrinterState::Paused {
                reason: PauseReason::Runout,
            }
        }),
        ("not_accepting", model(), |p| {
            p.settings.queue.accept = QueueAccept::No
        }),
        ("not_accepting", model(), |p| {
            p.settings.queue.accept = QueueAccept::OnlyMine
        }),
        ("nozzle_unknown", model(), |p| {
            p.settings.machine.nozzle_diameter_mm = None
        }),
        ("nozzle_mismatch", sliced(), |p| {
            p.settings.machine.nozzle_diameter_mm = Some(0.6)
        }),
        ("material_not_loaded", model(), |p| {
            p.settings.materials_loaded.clear()
        }),
        ("material_not_loaded", sliced(), |p| {
            p.settings.materials_loaded[0].material = "PETG".into()
        }),
        ("size_unknown", model(), |p| {
            p.settings.machine.build_volume_mm = None
        }),
        ("too_large", model(), |p| {
            p.settings.machine.build_volume_mm = Some(BuildVolume {
                x: 40.0,
                y: 220.0,
                z: 250.0,
            })
        }),
        ("too_large", sliced(), |p| {
            p.settings.machine.build_volume_mm = Some(BuildVolume {
                x: 220.0,
                y: 220.0,
                z: 40.0,
            })
        }),
        ("caps_unknown", model(), |p| {
            p.settings.machine.max_bed_c = None
        }),
        ("over_cap", sliced(), |p| {
            p.settings.machine.max_nozzle_c = Some(200)
        }),
        ("not_same_profile", sliced(), |p| {
            p.profile = Some(hash('b'))
        }),
        ("not_same_profile", sliced(), |p| p.profile = None),
    ];
    for (reason, job, spoil) in cases {
        let mut ps = vec![printer(1), printer(2)];
        spoil(&mut ps[0]);
        let r = pick(&job, &ps);
        assert_eq!(r.printer_id, Some(id(2)), "{reason}");
        let c = r.candidates.iter().find(|c| c.printer_id == id(1)).unwrap();
        assert!(!c.eligible, "{reason}");
        assert_eq!(c.reason, Some(reason));
        // Eligible ones come first.
        assert_eq!(r.candidates.last().unwrap().printer_id, id(1));
        // Only that printer: none qualifies.
        let r = pick(&job, &ps[..1]);
        assert_eq!(r.printer_id, None, "{reason}");
        assert_eq!(r.refusal_detail()["printers"][0]["reason"], reason);
    }

    // A model turned 90° about Z fits; a nozzle matches as the policy's
    // check 5 decides (within 0.001 mm), so 0.405 is not 0.4.
    let mut ps = vec![printer(1)];
    ps[0].settings.machine.build_volume_mm = Some(BuildVolume {
        x: 250.0,
        y: 120.0,
        z: 250.0,
    });
    let long = JobAsk::Model {
        material: Some("pla".into()),
        size_mm: Some([110.0, 240.0, 20.0]),
    };
    assert_eq!(pick(&long, &ps).printer_id, Some(id(1)));
    let mut ps = vec![printer(1)];
    ps[0].settings.machine.nozzle_diameter_mm = Some(0.4005);
    assert_eq!(pick(&sliced(), &ps).printer_id, Some(id(1)));
    ps[0].settings.machine.nozzle_diameter_mm = Some(0.405);
    let r = pick(&sliced(), &ps);
    assert_eq!(r.printer_id, None);
    assert_eq!(r.candidates[0].reason, Some("nozzle_mismatch"));
    // The build volume is the policy's too: the smaller of the person's and
    // the detected one, so a bed the printer reports as smaller decides.
    let mut ps = vec![printer(1)];
    ps[0].settings.machine.build_volume_mm = Some(BuildVolume {
        x: 300.0,
        y: 300.0,
        z: 300.0,
    });
    ps[0].settings.capabilities.build_volume_mm = Some(BuildVolume {
        x: 200.0,
        y: 200.0,
        z: 200.0,
    });
    let big = JobAsk::Model {
        material: Some("pla".into()),
        size_mm: Some([250.0, 250.0, 20.0]),
    };
    let r = pick(&big, &ps);
    assert_eq!(r.printer_id, None);
    assert_eq!(r.candidates[0].reason, Some("too_large"));
    // A STEP model's size is the slicer's to measure.
    let step = JobAsk::Model {
        material: None,
        size_mm: None,
    };
    assert_eq!(pick(&step, &[printer(1)]).printer_id, Some(id(1)));
    // only_mine accepts a person's job.
    let mut ps = vec![printer(1)];
    ps[0].settings.queue.accept = QueueAccept::OnlyMine;
    let job = model();
    let mut a = ask(&job);
    a.queued_by_person = true;
    assert_eq!(route(&a, &inputs(&ps)).printer_id, Some(id(1)));
    // Uploaded G-code (no profile): only its own printer.
    let uploaded = JobAsk::Sliced {
        material: "PLA".into(),
        nozzle_c: 210,
        bed_c: 60,
        extents_mm: None,
        nozzle_diameter_mm: None,
        profile_sha256: None,
        own_printer: id(2),
    };
    let r = pick(&uploaded, &[printer(1), printer(2)]);
    assert_eq!(r.printer_id, Some(id(2)));
    // The kill switch: nothing is routed.
    let job = model();
    let mut a = ask(&job);
    a.kill_switch = true;
    let r = route(&a, &inputs(&[printer(1), printer(2)]));
    assert_eq!(r.printer_id, None);
    assert!(
        r.candidates
            .iter()
            .all(|c| c.reason == Some("suspended_by_kill_switch"))
    );
    // Re-routing leaves the old printer out entirely.
    let mut a = ask(&job);
    let old = id(1);
    a.exclude = Some(&old);
    let r = route(&a, &inputs(&[printer(1), printer(2)]));
    assert_eq!(r.printer_id, Some(id(2)));
    assert_eq!(r.candidates.len(), 1);
}

#[test]
fn routing_respects_allow_list() {
    let job = model();
    // The best printer by every key is outside the allow-list: never
    // picked, listed or named.
    let mut ps = vec![printer(1), printer(2)];
    ps[0].allowed = false;
    ps[1].ahead = 5;
    let r = pick(&job, &ps);
    assert_eq!(r.printer_id, Some(id(2)));
    assert!(r.candidates.iter().all(|c| c.printer_id != id(1)));
    let detail = r.refusal_detail().to_string();
    assert!(!detail.contains(id(1).as_str()));
    // Only printers outside it: nothing qualifies and nothing is named.
    ps[1].allowed = false;
    let r = pick(&job, &ps);
    assert_eq!(r.printer_id, None);
    assert!(r.candidates.is_empty());
    assert_eq!(r.refusal_detail(), serde_json::json!({"printers": []}));
}

#[test]
fn routing_never_uses_approval_mode() {
    // Every approval mode and auto-approve setting on either printer gives
    // the same route: the mode is not an input.
    let job = model();
    let base = vec![printer(1), printer(2)];
    let expected = pick(&job, &base);
    for (a, b) in [
        (ApprovalMode::AutoApprove, ApprovalMode::AlwaysAsk),
        (ApprovalMode::AlwaysAsk, ApprovalMode::AutoApprove),
        (ApprovalMode::AutoApprove, ApprovalMode::AutoApprove),
    ] {
        let mut ps = base.clone();
        ps[0].settings.approval_mode = a;
        ps[1].settings.approval_mode = b;
        ps[0].settings.auto_approve.max_bed_c = Some(10);
        ps[1].settings.auto_approve.materials = vec!["PLA".into()];
        assert_eq!(pick(&job, &ps), expected, "{a:?} {b:?}");
        assert_eq!(pick(&sliced(), &ps), pick(&sliced(), &base));
    }
}
