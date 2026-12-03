//! Local settings: the "Allow auto-approve" tick is set only through the
//! tray, reported read-only, and never set by `config.sync`.

use std::sync::Arc;

use refab_config::{ApprovalMode, BedClearAck, KeepAwake as KeepAwakeMode};
use refab_protocol::token::{Approval, AutoApproveLimits, BedClear};
use refab_protocol::{AgentId, BridgeBody, CommandBody, RejectReason, UserId};
use serde_json::json;

use super::spy::SpyDrivers;
use super::*;

fn local_reports(h: &Harness) -> Vec<bool> {
    h.sent(|b| match b {
        BridgeBody::PrinterLocalSettings(s) => Some(s.allow_auto_approve),
        _ => None,
    })
}

#[tokio::test(start_paused = true)]
async fn local_settings_reported_read_only() {
    let mut h = Harness::ready(Arc::new(SpyDrivers::default())).await;
    // Reported (off) when the printer is added, and in the snapshot.
    assert_eq!(local_reports(&h), vec![false]);
    assert!(!h.snapshot().local_settings.allow_auto_approve);

    // The tray ticks it: persisted, reported, in the snapshot.
    h.core.set_allow_auto_approve(&h.printer, true).unwrap();
    assert!(h.core.allow_auto_approve(&h.printer));
    assert_eq!(local_reports(&h), vec![false, true]);
    assert!(h.snapshot().local_settings.allow_auto_approve);

    // Kept across a restart.
    h.restart().await;
    assert!(h.snapshot().local_settings.allow_auto_approve);

    // Unknown printers are refused.
    let other = PrinterId::parse(&format!("prn_{}", ulid(99))).unwrap();
    assert!(h.core.set_allow_auto_approve(&other, true).is_err());

    // Untick.
    h.core.set_allow_auto_approve(&h.printer, false).unwrap();
    assert!(!h.snapshot().local_settings.allow_auto_approve);
    // Settings sync never touches it, either way.
    h.core.set_allow_auto_approve(&h.printer, true).unwrap();
    h.bridge_settings.keep_awake = KeepAwakeMode::Never;
    h.sync().await;
    assert!(h.snapshot().local_settings.allow_auto_approve);
}

/// Put `allow_auto_approve: true` everywhere a `config.sync` could carry
/// it, as a hostile or buggy hub would, and parse it as the link does.
fn sync_with_local_tick(sync: refab_protocol::commands::ConfigSync, h: &mut Harness) -> Command {
    let command = h.cmd(CommandBody::ConfigSync(sync));
    let mut raw = serde_json::to_value(&command).unwrap();
    raw["payload"]["bridge"]["allow_auto_approve"] = json!(true);
    for p in raw["payload"]["printers"].as_array_mut().unwrap() {
        p["settings"]["allow_auto_approve"] = json!(true);
        p["settings"]["auto_approve"]["allow_auto_approve"] = json!(true);
    }
    raw["payload"]["allow_auto_approve"] = json!(true);
    serde_json::from_value(raw).unwrap()
}

#[tokio::test(start_paused = true)]
async fn config_sync_cannot_set_allow_auto_approve() {
    let mut h = Harness::ready(Arc::new(SpyDrivers::default())).await;
    let agent = AgentId::parse(&format!("agt_{}", ulid(1))).unwrap();
    let user = UserId::parse(&format!("usr_{}", ulid(1))).unwrap();
    // The hub puts the printer in auto_approve (cloud side, allowed) ...
    h.printer_settings.approval_mode = ApprovalMode::AutoApprove;
    h.printer_settings.auto_approve.allowed_agents = vec![agent.clone()];
    h.printer_settings.auto_approve.bed_clear_ack = Some(BedClearAck {
        user: user.clone(),
        printer: h.printer.clone(),
        at: Timestamp::from_unix_seconds(T0 - 86_400).unwrap(),
    });
    let sync = refab_config::sync::config_sync(
        7,
        &h.bridge_settings,
        &[(h.printer.clone(), h.printer_settings.clone())],
    );
    // ... and tries to tick the local opt-in too.
    let command = sync_with_local_tick(sync, &mut h);
    let id = command.id().clone();
    Harness::accepted(&h.send(command).await);
    assert_eq!(h.result(&id).await, Outcome::Ok);

    assert!(!h.core.allow_auto_approve(&h.printer));
    assert!(!h.snapshot().local_settings.allow_auto_approve);
    assert_eq!(local_reports(&h), vec![false], "no local change reported");

    // So a standing (auto-approved) start is refused at the bridge.
    let file = gcode(10);
    let job = h.prepare(&file).await;
    let standing = |h: &mut Harness| {
        let mut claims = h.human_claims(&job, sha(&file));
        let ack_at = Timestamp::from_unix_seconds(T0 - 86_400).unwrap();
        claims.approval = Approval::Standing {
            ack_by_user: user.clone(),
            ack_at,
            limits: AutoApproveLimits {
                agent_id: agent.clone(),
                materials: vec!["PLA".into()],
                max_nozzle_c: 230,
                max_bed_c: 90,
                max_duration_s: 4 * 3600,
            },
        };
        claims.bed_clear = Some(BedClear::StandingAck {
            by_user: user.clone(),
            at: ack_at,
        });
        // A standing token lives at most 120 s.
        claims.expires_at = claims.issued_at.checked_add_seconds(120).unwrap();
        let token = h.mint(claims);
        h.cmd(CommandBody::JobStart(refab_protocol::commands::JobStart {
            job_id: job.clone(),
            token,
        }))
    };
    let start = standing(&mut h);
    Harness::rejected(
        &h.send(start).await,
        RejectReason::AutoApproveNotAllowedLocally,
    );

    // Only the person at the PC can tick it; then the same kind of start
    // passes the gate.
    h.core.set_allow_auto_approve(&h.printer, true).unwrap();
    let start = standing(&mut h);
    Harness::accepted(&h.send(start).await);
}

/// Builds spy drivers and keeps the caps handle each one was given.
#[derive(Default)]
struct CapsSpy {
    inner: SpyDrivers,
    caps: Mutex<Vec<refab_driver_moonraker::UserCaps>>,
}

impl DriverFactory for CapsSpy {
    fn supports(&self, name: &DriverName) -> bool {
        self.inner.supports(name)
    }

    fn create(
        &self,
        printer: &PrinterId,
        config: &PrinterConfig,
        access_code: Option<Secret>,
    ) -> Result<Box<dyn PrinterDriver>, String> {
        self.inner.create(printer, config, access_code)
    }

    fn create_with_caps(
        &self,
        printer: &PrinterId,
        config: &PrinterConfig,
        access_code: Option<Secret>,
        caps: &refab_driver_moonraker::UserCaps,
    ) -> Result<Box<dyn PrinterDriver>, String> {
        self.caps.lock().unwrap().push(caps.clone());
        self.inner.create(printer, config, access_code)
    }

    fn discover(&self) -> Vec<PrinterDiscovered> {
        Vec::new()
    }
}

#[tokio::test(start_paused = true)]
async fn drivers_get_the_persons_caps_from_every_sync() {
    use refab_driver_moonraker::TempCaps;
    let drivers = Arc::new(CapsSpy::default());
    let mut h = Harness::ready(drivers.clone()).await;
    let caps = drivers.caps.lock().unwrap()[0].clone();
    assert_eq!(
        caps.get(),
        TempCaps {
            nozzle_c: Some(250.0),
            bed_c: Some(100.0),
        }
    );
    // The person lowers a cap: the driver's handle follows the next sync.
    h.printer_settings.safety.max_nozzle_c = Some(220);
    h.sync().await;
    assert_eq!(caps.get().nozzle_c, Some(220.0));
    // A cap that becomes unknown refuses heat in the driver too.
    h.printer_settings.safety.max_bed_c = None;
    h.printer_settings.machine.max_bed_c = None;
    h.sync().await;
    assert_eq!(caps.get().bed_c, None);
}
