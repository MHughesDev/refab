//! One module per gate rule, in the spec's order. Test names follow the
//! package's "Done when" list.

use super::*;
use refab_protocol::AckStatus;

mod rule1_expiry {
    use super::*;

    #[test]
    fn expired_rejected() {
        let mut w = World::new();
        let mut gate = World::gate();
        let cmd = w.cmd_at(w_body_heat(), at(-120), at(-60));
        assert_status(&w.check(&mut gate, &cmd), AckStatus::Expired);
        // Born expired: expires_at ≤ ts.
        let cmd = w.cmd_at(w_body_heat(), at(0), at(0));
        assert_status(&w.check(&mut gate, &cmd), AckStatus::Expired);
        let cmd = w.cmd_at(w_body_heat(), at(10), at(5));
        assert_status(&w.check(&mut gate, &cmd), AckStatus::Expired);
    }

    #[test]
    fn expires_at_boundary() {
        let mut w = World::new();
        let mut gate = World::gate();
        // now == expires_at: expired.
        let cmd = w.cmd_at(w_body_heat(), at(-60), at(0));
        assert_status(&w.check(&mut gate, &cmd), AckStatus::Expired);
        // One second before: valid.
        let cmd = w.cmd_at(w_body_heat(), at(-59), at(1));
        assert_accepted(&w.check(&mut gate, &cmd));
    }

    #[test]
    fn lifetime_over_10_min_rejected() {
        let mut w = World::new();
        let mut gate = World::gate();
        let cmd = w.cmd_at(w_body_heat(), at(0), at(601));
        assert_rejected(
            &w.check(&mut gate, &cmd),
            Rule::Expiry,
            RejectReason::LifetimeTooLong,
        );
        // Exactly 600 s is allowed, whatever the printer's setting says.
        w.set_printer(|p| p.command_expiry_s = 1);
        let cmd = w.cmd_at(w_body_heat(), at(0), at(600));
        assert_accepted(&w.check(&mut gate, &cmd));
    }

    #[test]
    fn expiry_uses_hub_time_when_the_offset_is_known() {
        let mut w = World::new();
        let mut gate = World::gate();
        // Bridge clock 20 s behind the hub: the command expired on hub time.
        w.offset = Some(20);
        let cmd = w.cmd_at(w_body_heat(), at(-40), at(10));
        assert_status(&w.check(&mut gate, &cmd), AckStatus::Expired);
    }

    pub(super) fn w_body_heat() -> CommandBody {
        CommandBody::PrinterSetTemperature(SetTemperature {
            heater: Heater::Nozzle,
            index: 0,
            target_c: 200.0,
        })
    }
}

mod rule2_dedupe {
    use super::*;
    use crate::dedupe::{DedupeKey, FileStore, StoreError, test_dirs};

    #[test]
    fn duplicate_rejected() {
        let mut w = World::new();
        let mut gate = World::gate();
        let cmd = w.home();
        assert_accepted(&w.check(&mut gate, &cmd));
        assert_status(&w.check(&mut gate, &cmd), AckStatus::Duplicate);
        // A different ID with the same content is a new command.
        let again = w.home();
        assert_accepted(&w.check(&mut gate, &again));
    }

    #[test]
    fn dedupe_survives_restart() {
        let dir = test_dirs::fresh("survives-restart");
        let path = dir.join("dedupe.txt");
        let mut w = World::new();
        let cmd = w.home();

        let (store, start) = FileStore::open(&path, w.now);
        let mut gate = Gate::new(store, start, w.now);
        assert_accepted(&w.check(&mut gate, &cmd));
        drop(gate);

        // The bridge restarts a few seconds later and reopens the file.
        w.now = at(5);
        let (store, start) = FileStore::open(&path, w.now);
        assert_eq!(start, StoreStart::Loaded);
        let mut gate = Gate::new(store, start, w.now);
        assert_status(&w.check(&mut gate, &cmd), AckStatus::Duplicate);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn lost_store_rejects_commands_older_than_start() {
        let mut w = World::new();
        let started = at(0);
        w.now = at(5);
        let mut gate = Gate::new(MemoryStore::new(), StoreStart::Lost, started);
        let old = w.cmd_at(rule1_expiry::w_body_heat(), at(-1), at(59));
        assert_status(&w.check(&mut gate, &old), AckStatus::Duplicate);
        // Except stop-direction: a store failure never blocks stopping. An
        // unexpired cancel from before the start runs, once.
        let cancel = CommandBody::JobCancel(JobRef { job_id: w.job_id() });
        let old_cancel = w.cmd_at(cancel.clone(), at(-30), at(30));
        assert_accepted(&w.check(&mut gate, &old_cancel));
        assert_status(&w.check(&mut gate, &old_cancel), AckStatus::Duplicate);
        // An expired one does not.
        let stale_cancel = w.cmd_at(cancel.clone(), at(-90), at(-30));
        assert_status(&w.check(&mut gate, &stale_cancel), AckStatus::Expired);
        // Sent at or after the start: normal.
        let new = w.cmd_at(rule1_expiry::w_body_heat(), started, at(60));
        assert_accepted(&w.check(&mut gate, &new));
        let new_cancel = w.cmd_at(cancel, at(1), at(61));
        assert_accepted(&w.check(&mut gate, &new_cancel));

        // A corrupt file store opens as lost.
        let dir = test_dirs::fresh("lost-store");
        let path = dir.join("dedupe.txt");
        std::fs::write(&path, "not a dedupe store").unwrap();
        let (store, start) = FileStore::open(&path, w.now);
        assert_eq!(start, StoreStart::Lost);
        let mut gate = Gate::new(store, start, started);
        let old = w.cmd_at(rule1_expiry::w_body_heat(), at(-1), at(59));
        assert_status(&w.check(&mut gate, &old), AckStatus::Duplicate);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn lost_store_rejects_tokens_issued_before_start() {
        let mut w = World::new();
        w.now = at(5);
        let mut gate = Gate::new(MemoryStore::new(), StoreStart::Lost, at(0));
        let mut claims = w.human_claims();
        claims.issued_at = at(-10);
        let token = w.mint(claims);
        let cmd = w.start_with(token);
        assert_rejected(
            &w.check(&mut gate, &cmd),
            Rule::Token,
            RejectReason::TokenInvalid,
        );
    }

    #[test]
    fn ids_recorded_on_reject_too() {
        let mut w = World::new();
        let mut gate = World::gate();
        // Rejected for clock skew (retryable): the same ID is still spent.
        w.offset = None;
        let cmd = w.home();
        assert_rejected(
            &w.check(&mut gate, &cmd),
            Rule::Clock,
            RejectReason::ClockSkew,
        );
        assert!(
            gate.store()
                .contains(&DedupeKey::Command(cmd.id().clone()))
                .unwrap()
        );
        w.offset = Some(0);
        assert_status(&w.check(&mut gate, &cmd), AckStatus::Duplicate);
        // Expired ones too.
        let old = w.cmd_at(rule1_expiry::w_body_heat(), at(-120), at(-60));
        assert_status(&w.check(&mut gate, &old), AckStatus::Expired);
        assert!(
            gate.store()
                .contains(&DedupeKey::Command(old.id().clone()))
                .unwrap()
        );
        // And malformed ones, by the ID read from them.
        let id = w.msg_id();
        let v = gate.reject_malformed(Some(&id), w.now);
        assert_eq!(v.reason(), Some(RejectReason::Malformed));
        assert!(gate.store().contains(&DedupeKey::Command(id)).unwrap());
    }

    /// A store that cannot answer or record.
    struct BrokenStore;

    impl DedupeStore for BrokenStore {
        fn contains(&self, _: &DedupeKey) -> Result<bool, StoreError> {
            Err(StoreError("unreadable".into()))
        }
        fn record(&mut self, _: DedupeKey, _: Timestamp) -> Result<(), StoreError> {
            Err(StoreError("unwritable".into()))
        }
    }

    /// Reads fine, cannot write.
    #[derive(Default)]
    struct ReadOnlyStore;

    impl DedupeStore for ReadOnlyStore {
        fn contains(&self, _: &DedupeKey) -> Result<bool, StoreError> {
            Ok(false)
        }
        fn record(&mut self, _: DedupeKey, _: Timestamp) -> Result<(), StoreError> {
            Err(StoreError("disk full".into()))
        }
    }

    /// Runs `cmd` twice on a gate over `store`: the first passes, the
    /// repeat is a duplicate (the ID is kept in memory).
    fn stop_runs_once<S: DedupeStore>(w: &World, store: S, cmd: &Command) {
        let mut gate = Gate::new(store, StoreStart::Loaded, at(-3600));
        assert_accepted(&w.check(&mut gate, cmd));
        assert_status(&w.check(&mut gate, cmd), AckStatus::Duplicate);
        // And a lost store at start-up does not block it either.
    }

    #[test]
    fn store_failure_still_allows_emergency_stop() {
        let mut w = World::new();
        w.state = Some(PrinterState::Printing);
        let estop = w.estop();
        stop_runs_once(&w, BrokenStore, &estop);
        let estop = w.estop();
        stop_runs_once(&w, ReadOnlyStore, &estop);
        // Still bounded by expiry.
        let mut gate = Gate::new(BrokenStore, StoreStart::Lost, at(0));
        let stale = w.cmd_at(
            CommandBody::PrinterEmergencyStop(Empty {}),
            at(-120),
            at(-60),
        );
        assert_status(&w.check(&mut gate, &stale), AckStatus::Expired);
        let fresh = w.estop();
        assert_accepted(&w.check(&mut gate, &fresh));
    }

    #[test]
    fn store_failure_still_allows_cancel() {
        let mut w = World::new();
        w.state = Some(PrinterState::Printing);
        let cancel = w.cancel();
        stop_runs_once(&w, BrokenStore, &cancel);
        let cancel = w.cancel();
        stop_runs_once(&w, ReadOnlyStore, &cancel);
        let pause = w.pause();
        stop_runs_once(&w, BrokenStore, &pause);
        let off = w.heat(Heater::Nozzle, 0.0);
        stop_runs_once(&w, BrokenStore, &off);
    }

    #[test]
    fn store_failure_refuses_start() {
        let mut w = World::new();
        let mut gate = Gate::new(BrokenStore, StoreStart::Loaded, at(-3600));
        let start = w.start();
        assert_status(&w.check(&mut gate, &start), AckStatus::Duplicate);
        let mut gate = Gate::new(ReadOnlyStore, StoreStart::Loaded, at(-3600));
        let start = w.start();
        assert!(!w.check(&mut gate, &start).is_accepted());
        // Lost at start-up: a start sent before the bridge started is refused.
        let mut gate = Gate::new(MemoryStore::new(), StoreStart::Lost, at(0));
        w.now = at(5);
        let claims = w.human_claims();
        let token = w.mint(claims);
        let body = CommandBody::JobStart(JobStart {
            job_id: w.job_id(),
            token,
        });
        let start = w.cmd_at(body, at(-1), at(59));
        assert_status(&w.check(&mut gate, &start), AckStatus::Duplicate);
    }

    #[test]
    fn store_errors_fail_closed() {
        let mut w = World::new();
        let mut gate = Gate::new(BrokenStore, StoreStart::Loaded, at(-3600));
        for cmd in [w.home(), w.heat(Heater::Nozzle, 200.0), w.start()] {
            assert_status(&w.check(&mut gate, &cmd), AckStatus::Duplicate);
        }
        let mut gate = Gate::new(ReadOnlyStore, StoreStart::Loaded, at(-3600));
        let cmd = w.home();
        assert_status(&w.check(&mut gate, &cmd), AckStatus::Duplicate);
        // A start cannot spend its token: refused at rule 6.
        let cmd = w.start();
        assert_rejected(
            &w.check(&mut gate, &cmd),
            Rule::Token,
            RejectReason::TokenInvalid,
        );
        // A rejection keeps its own reason.
        w.offset = None;
        let cmd = w.home();
        assert_rejected(
            &w.check(&mut gate, &cmd),
            Rule::Clock,
            RejectReason::ClockSkew,
        );
    }
}

mod rule3_clock {
    use super::*;

    #[test]
    fn unknown_offset_blocks_start_heat_move_resume() {
        let mut w = World::new();
        let mut gate = World::gate();
        w.offset = None;
        let start = w.start();
        let heat = w.heat(Heater::Bed, 60.0);
        let home = w.home();
        for cmd in [start, heat, home] {
            assert_rejected(
                &w.check(&mut gate, &cmd),
                Rule::Clock,
                RejectReason::ClockSkew,
            );
        }
        w.fault_pause(PauseReason::Command);
        let resume = w.resume(None);
        assert_rejected(
            &w.check(&mut gate, &resume),
            Rule::Clock,
            RejectReason::ClockSkew,
        );
        w.state = Some(PrinterState::Idle);
        w.set_printer(|p| p.safety.raw_gcode_allowed = true);
        let raw = w.raw("G28");
        assert_rejected(
            &w.check(&mut gate, &raw),
            Rule::Clock,
            RejectReason::ClockSkew,
        );
    }

    #[test]
    fn skew_over_30s_blocks() {
        let mut w = World::new();
        let mut gate = World::gate();
        for (offset, ok) in [
            (30, true),
            (-30, true),
            (31, false),
            (-31, false),
            (3600, false),
        ] {
            w.offset = Some(offset);
            // Keep the command valid on hub time.
            w.now = at(-offset);
            let cmd = w.cmd_at(rule1_expiry::w_body_heat(), at(0), at(60));
            let v = w.check(&mut gate, &cmd);
            if ok {
                assert_accepted(&v);
            } else {
                assert_rejected(&v, Rule::Clock, RejectReason::ClockSkew);
            }
        }
    }

    #[test]
    fn skew_never_blocks_pause_cancel_estop() {
        let mut w = World::new();
        let mut gate = World::gate();
        for offset in [None, Some(31), Some(-3600)] {
            w.offset = offset;
            w.now = at(-offset.unwrap_or(0));
            for cmd in [w.pause(), w.cancel(), w.estop()] {
                let cmd = w.cmd_at(cmd.body().clone(), at(0), at(60));
                assert_accepted(&w.check(&mut gate, &cmd));
            }
        }
    }
}

mod rule4_synced {
    use super::*;

    #[test]
    fn no_config_blocks_physical() {
        let mut w = World::new();
        let mut gate = World::gate();
        w.sync = None;
        w.local.allow_auto_approve = true;
        let start = w.start();
        let heat = w.heat(Heater::Nozzle, 180.0);
        let home = w.home();
        let raw = w.raw("G28");
        for cmd in [start, heat, home, raw] {
            let v = w.check(&mut gate, &cmd);
            assert_rejected(&v, Rule::SyncedSettings, RejectReason::SettingsNotSynced);
        }
        w.fault_pause(PauseReason::Command);
        let resume = w.resume(None);
        assert_rejected(
            &w.check(&mut gate, &resume),
            Rule::SyncedSettings,
            RejectReason::SettingsNotSynced,
        );
    }

    #[test]
    fn no_config_allows_stop_direction() {
        let mut w = World::new();
        let mut gate = World::gate();
        w.sync = None;
        w.state = Some(PrinterState::Printing);
        for cmd in [w.pause(), w.cancel(), w.estop()] {
            assert_accepted(&w.check(&mut gate, &cmd));
        }
        // And the config.sync itself.
        let sync = config_sync(1, &ResolvedBridge::default(), &[]);
        let cmd = w.cmd(CommandBody::ConfigSync(sync));
        assert_accepted(&w.check(&mut gate, &cmd));
    }

    #[test]
    fn unsynced_change_cannot_loosen_limit() {
        let mut w = World::new();
        let mut gate = World::gate();
        let heat = w.heat(Heater::Nozzle, 255.0);
        assert_rejected(
            &w.check(&mut gate, &heat),
            Rule::TempCaps,
            RejectReason::OverCap,
        );

        // A config.sync that raises the cap but fails from_settings (a
        // field missing): not synced, so nothing physical runs on it.
        let mut raised = w.printer.clone();
        raised.safety.max_nozzle_c = Some(260);
        let mut sync = config_sync(
            2,
            &ResolvedBridge::default(),
            &[(w.printer_id.clone(), raised.clone())],
        );
        let mut map = sync.printers[0].settings.as_map().clone();
        map.remove("command_expiry_s");
        sync.printers[0].settings = refab_protocol::commands::Settings::new(map);
        w.sync = Some(sync);
        let heat = w.heat(Heater::Nozzle, 255.0);
        assert_rejected(
            &w.check(&mut gate, &heat),
            Rule::SyncedSettings,
            RejectReason::SettingsNotSynced,
        );

        // A synced cap over the printer's max never lifts the effective cap
        // above that max.
        let mut over = w.printer.clone();
        over.safety.max_nozzle_c = Some(300);
        w.sync = Some(config_sync(
            3,
            &ResolvedBridge::default(),
            &[(w.printer_id.clone(), over)],
        ));
        let heat = w.heat(Heater::Nozzle, 280.0);
        assert_rejected(
            &w.check(&mut gate, &heat),
            Rule::TempCaps,
            RejectReason::OverCap,
        );

        // Invalid bridge settings: nothing is synced.
        let mut sync = config_sync(
            4,
            &ResolvedBridge::default(),
            &[(w.printer_id.clone(), w.printer.clone())],
        );
        sync.bridge = refab_protocol::commands::Settings::default();
        w.sync = Some(sync);
        let heat = w.heat(Heater::Nozzle, 200.0);
        assert_rejected(
            &w.check(&mut gate, &heat),
            Rule::SyncedSettings,
            RejectReason::SettingsNotSynced,
        );

        // The same printer twice in one sync: not synced.
        let sync = config_sync(
            5,
            &ResolvedBridge::default(),
            &[
                (w.printer_id.clone(), w.printer.clone()),
                (w.printer_id.clone(), raised),
            ],
        );
        w.sync = Some(sync);
        let heat = w.heat(Heater::Nozzle, 255.0);
        assert_rejected(
            &w.check(&mut gate, &heat),
            Rule::SyncedSettings,
            RejectReason::SettingsNotSynced,
        );
    }
}

mod rule5_allowed {
    use super::*;
    use refab_config::RemoteAction;

    #[test]
    fn disallowed_type_rejected() {
        let mut w = World::new();
        let mut gate = World::gate();
        w.set_printer(|p| p.safety.allowed_remote_actions = vec![RemoteAction::Camera]);
        let start = w.start();
        let heat = w.heat(Heater::Nozzle, 200.0);
        let home = w.home();
        for cmd in [start, heat, home] {
            assert_rejected(
                &w.check(&mut gate, &cmd),
                Rule::AllowedSet,
                RejectReason::NotAllowed,
            );
        }
        w.fault_pause(PauseReason::Command);
        let resume = w.resume(None);
        assert_rejected(
            &w.check(&mut gate, &resume),
            Rule::AllowedSet,
            RejectReason::NotAllowed,
        );
        // Stop-direction is always allowed, even with an empty list.
        w.set_printer(|p| p.safety.allowed_remote_actions = vec![]);
        for cmd in [w.pause(), w.cancel(), w.estop()] {
            assert_accepted(&w.check(&mut gate, &cmd));
        }
        let snap = w.cmd(CommandBody::CameraRequestSnapshot(
            refab_protocol::commands::CameraRequestSnapshot {
                upload_url: serde_json::from_value(serde_json::json!("https://up.example/x"))
                    .unwrap(),
            },
        ));
        assert_rejected(
            &w.check(&mut gate, &snap),
            Rule::AllowedSet,
            RejectReason::NotAllowed,
        );
    }

    #[test]
    fn unknown_printer_not_allowed() {
        let mut w = World::new();
        let mut gate = World::gate();
        w.sync = Some(config_sync(1, &ResolvedBridge::default(), &[]));
        let heat = w.heat(Heater::Nozzle, 200.0);
        assert_rejected(
            &w.check(&mut gate, &heat),
            Rule::AllowedSet,
            RejectReason::NotAllowed,
        );
    }

    #[test]
    fn raw_gcode_off_by_default() {
        let mut w = World::new();
        let mut gate = World::gate();
        assert!(!w.printer.safety.raw_gcode_allowed);
        let raw = w.raw("G28");
        assert_rejected(
            &w.check(&mut gate, &raw),
            Rule::AllowedSet,
            RejectReason::NotAllowed,
        );
    }

    #[test]
    fn raw_gcode_when_enabled() {
        let mut w = World::new();
        let mut gate = World::gate();
        w.set_printer(|p| p.safety.raw_gcode_allowed = true);
        for ok in ["G28", "M500", "M104 S250", "M112"] {
            let raw = w.raw(ok);
            assert_accepted(&w.check(&mut gate, &raw));
        }
        // Still within caps, and never the always-refused codes.
        let raw = w.raw("M104 S251");
        assert_rejected(
            &w.check(&mut gate, &raw),
            Rule::TempCaps,
            RejectReason::OverCap,
        );
        let raw = w.raw("M104 S{t}");
        assert_rejected(
            &w.check(&mut gate, &raw),
            Rule::TempCaps,
            RejectReason::OverCap,
        );
        for refused in ["M997", "M32 job.gco", "M30 old.gco"] {
            let raw = w.raw(refused);
            assert_rejected(
                &w.check(&mut gate, &raw),
                Rule::GcodeScan,
                RejectReason::NotAllowed,
            );
        }
        // And only idle or paused.
        w.state = Some(PrinterState::Printing);
        let raw = w.raw("G28");
        assert_rejected(
            &w.check(&mut gate, &raw),
            Rule::PrinterState,
            RejectReason::PrinterNotIdle,
        );
    }
}

/// Rule 6, each case on `job.start` and on `job.resume` after a fault.
mod rule6_token {
    use super::*;

    /// How a case builds its command.
    enum On {
        Start,
        FaultResume,
    }

    fn command(w: &mut World, on: &On, token: Option<ApprovalToken>) -> Command {
        match on {
            On::Start => w.start_with(token.expect("a start always carries a token")),
            On::FaultResume => {
                w.fault_pause(PauseReason::Runout);
                w.resume(token)
            }
        }
    }

    fn claims(w: &mut World, on: &On) -> ApprovalClaims {
        let mut claims = w.human_claims();
        if matches!(on, On::FaultResume) {
            claims.bed_clear = None;
        }
        claims
    }

    /// Run `case` on both commands; it must be rejected `token_invalid`.
    fn rejected_on_both(case: impl Fn(&mut World, ApprovalClaims) -> ApprovalToken) {
        for on in [On::Start, On::FaultResume] {
            let mut w = World::new();
            let mut gate = World::gate();
            let c = claims(&mut w, &on);
            let token = case(&mut w, c);
            let cmd = command(&mut w, &on, Some(token));
            assert_rejected(
                &w.check(&mut gate, &cmd),
                Rule::Token,
                RejectReason::TokenInvalid,
            );
        }
    }

    #[test]
    fn token_missing() {
        // A start without a token does not parse: malformed.
        let mut w = World::new();
        let mut gate = World::gate();
        let cmd = w.start();
        let mut json = serde_json::to_value(&cmd).unwrap();
        json["payload"].as_object_mut().unwrap().remove("token");
        assert!(serde_json::from_value::<Command>(json.clone()).is_err());
        let id = refab_protocol::peek_message_id(&json);
        let v = gate.reject_malformed(id.as_ref(), w.now);
        assert_eq!(v.reason(), Some(RejectReason::Malformed));
        assert!(!v.reason().unwrap().is_retryable());
        // A resume after a fault without one: token_invalid.
        let cmd = command(&mut w, &On::FaultResume, None);
        assert_rejected(
            &w.check(&mut gate, &cmd),
            Rule::Token,
            RejectReason::TokenInvalid,
        );
    }

    #[test]
    fn bad_signature() {
        rejected_on_both(|w, claims| {
            let token = w.mint(claims);
            let mut json = serde_json::to_value(&token).unwrap();
            let sig = json["sig"].as_str().unwrap().to_owned();
            let flipped = if sig.starts_with('0') { "1" } else { "0" };
            json["sig"] = serde_json::Value::String(format!("{flipped}{}", &sig[1..]));
            serde_json::from_value(json).unwrap()
        });
        // Claims changed after signing.
        rejected_on_both(|w, claims| {
            let token = w.mint(claims);
            let mut json = serde_json::to_value(&token).unwrap();
            json["claims"]["expires_at"] = serde_json::json!(at(200).to_string());
            serde_json::from_value(json).unwrap()
        });
    }

    #[test]
    fn unpinned_key() {
        rejected_on_both(|w, claims| ApprovalToken::mint(claims, &w.unpinned).unwrap());
    }

    #[test]
    fn wrong_device() {
        rejected_on_both(|w, mut claims| {
            claims.device_id = DeviceId::parse(&format!("dev_{}", ulid(99))).unwrap();
            w.mint(claims)
        });
    }

    #[test]
    fn wrong_printer() {
        rejected_on_both(|w, mut claims| {
            claims.printer_id = PrinterId::parse(&format!("prn_{}", ulid(99))).unwrap();
            w.mint(claims)
        });
    }

    #[test]
    fn wrong_job() {
        rejected_on_both(|w, mut claims| {
            claims.job_id = JobId::parse(&format!("job_{}", ulid(99))).unwrap();
            w.mint(claims)
        });
        // Token and command agree, but the bridge prepared another job.
        for on in [On::Start, On::FaultResume] {
            let mut w = World::new();
            let mut gate = World::gate();
            let c = claims(&mut w, &on);
            let token = w.mint(c);
            let cmd = command(&mut w, &on, Some(token));
            let prepared = w.job.clone();
            w.job.as_mut().unwrap().job_id = JobId::parse(&format!("job_{}", ulid(98))).unwrap();
            assert_rejected(
                &w.check(&mut gate, &cmd),
                Rule::Token,
                RejectReason::TokenInvalid,
            );
            // No prepared job at all.
            w.job = prepared;
            let c = claims(&mut w, &on);
            let token = w.mint(c);
            let cmd = command(&mut w, &on, Some(token));
            w.job = None;
            assert_rejected(
                &w.check(&mut gate, &cmd),
                Rule::Token,
                RejectReason::TokenInvalid,
            );
        }
    }

    #[test]
    fn wrong_hash() {
        rejected_on_both(|w, mut claims| {
            claims.gcode_sha256 = sha(b"another file");
            w.mint(claims)
        });
    }

    #[test]
    fn expired() {
        rejected_on_both(|w, mut claims| {
            claims.issued_at = at(-300);
            claims.expires_at = at(0);
            w.mint(claims)
        });
    }

    #[test]
    fn reused() {
        for on in [On::Start, On::FaultResume] {
            let mut w = World::new();
            let mut gate = World::gate();
            let c = claims(&mut w, &on);
            let token = w.mint(c);
            let first = command(&mut w, &on, Some(token.clone()));
            assert_accepted(&w.check(&mut gate, &first));
            // A new command (new ID) carrying the same token.
            let second = command(&mut w, &on, Some(token));
            assert_rejected(
                &w.check(&mut gate, &second),
                Rule::Token,
                RejectReason::TokenInvalid,
            );
        }
    }

    #[test]
    fn valid_token_passes() {
        for on in [On::Start, On::FaultResume] {
            let mut w = World::new();
            let mut gate = World::gate();
            let c = claims(&mut w, &on);
            let token = w.mint(c);
            let cmd = command(&mut w, &on, Some(token));
            assert_accepted(&w.check(&mut gate, &cmd));
        }
    }

    #[test]
    fn token_spent_even_when_a_later_rule_rejects() {
        let mut w = World::new();
        let mut gate = World::gate();
        let claims = w.human_claims();
        let token = w.mint(claims);
        w.state = Some(PrinterState::Busy);
        let cmd = w.start_with(token.clone());
        assert_rejected(
            &w.check(&mut gate, &cmd),
            Rule::PrinterState,
            RejectReason::PrinterNotIdle,
        );
        w.state = Some(PrinterState::Idle);
        let retry = w.start_with(token);
        assert_rejected(
            &w.check(&mut gate, &retry),
            Rule::Token,
            RejectReason::TokenInvalid,
        );
    }

    #[test]
    fn verdict_never_shows_the_signature() {
        let mut w = World::new();
        let mut gate = World::gate();
        let claims = w.human_claims();
        let token = ApprovalToken::mint(claims, &w.unpinned).unwrap();
        let sig: String = token
            .signature_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let cmd = w.start_with(token);
        let v = w.check(&mut gate, &cmd);
        let shown = format!("{v} {v:?} {:?}", v.to_ack(cmd.id().clone()));
        assert!(!shown.contains(&sig), "{shown}");
        assert!(!shown.contains(&sig[..16]), "{shown}");
    }
}

mod rule7_bed_clear {
    use super::*;

    #[test]
    fn required_and_missing_rejected() {
        let mut w = World::new();
        let mut gate = World::gate();
        assert!(w.printer.safety.require_bed_clear);
        let mut claims = w.human_claims();
        claims.bed_clear = None;
        let token = w.mint(claims);
        let cmd = w.start_with(token);
        assert_rejected(
            &w.check(&mut gate, &cmd),
            Rule::BedClear,
            RejectReason::TokenInvalid,
        );
        // A human approval cannot carry the standing acknowledgment instead:
        // minting refuses it, and a token edited to carry it no longer verifies.
        let mut claims = w.human_claims();
        claims.bed_clear = Some(BedClear::StandingAck {
            by_user: w.user.clone(),
            at: at(0),
        });
        assert!(ApprovalToken::mint(claims.clone(), &w.signer).is_err());
        let mut signed = claims.clone();
        signed.bed_clear = None;
        let mut json = serde_json::to_value(w.mint(signed)).unwrap();
        json["claims"]["bed_clear"] = serde_json::to_value(&claims.bed_clear).unwrap();
        let forged: ApprovalToken = serde_json::from_value(json).unwrap();
        let cmd = w.start_with(forged);
        assert_rejected(
            &w.check(&mut gate, &cmd),
            Rule::Token,
            RejectReason::TokenInvalid,
        );
    }

    #[test]
    fn required_and_per_print_confirmation_passes() {
        let mut w = World::new();
        let mut gate = World::gate();
        let cmd = w.start();
        assert_accepted(&w.check(&mut gate, &cmd));
    }

    #[test]
    fn not_required_passes() {
        let mut w = World::new();
        let mut gate = World::gate();
        w.set_printer(|p| p.safety.require_bed_clear = false);
        let mut claims = w.human_claims();
        claims.bed_clear = None;
        let token = w.mint(claims);
        let cmd = w.start_with(token);
        assert_accepted(&w.check(&mut gate, &cmd));
    }

    #[test]
    fn standing_token_without_local_opt_in_rejected() {
        let mut w = World::new();
        let mut gate = World::gate();
        w.enable_auto_approve();
        w.local.allow_auto_approve = false;
        for require in [true, false] {
            w.set_printer(|p| p.safety.require_bed_clear = require);
            let cmd = w.standing_start();
            assert_rejected(
                &w.check(&mut gate, &cmd),
                Rule::BedClear,
                RejectReason::AutoApproveNotAllowedLocally,
            );
        }
    }

    #[test]
    fn standing_token_with_cloud_mode_off_rejected() {
        let mut w = World::new();
        let mut gate = World::gate();
        w.enable_auto_approve();
        w.set_printer(|p| {
            p.approval_mode = ApprovalMode::AlwaysAsk;
            p.auto_approve.bed_clear_ack = None;
        });
        assert!(w.local.allow_auto_approve);
        let cmd = w.standing_start();
        assert_rejected(
            &w.check(&mut gate, &cmd),
            Rule::BedClear,
            RejectReason::AutoApproveNotAllowedLocally,
        );
        // Both off.
        w.local.allow_auto_approve = false;
        let cmd = w.standing_start();
        assert_rejected(
            &w.check(&mut gate, &cmd),
            Rule::BedClear,
            RejectReason::AutoApproveNotAllowedLocally,
        );
    }

    #[test]
    fn standing_token_with_both_switches_passes() {
        let mut w = World::new();
        let mut gate = World::gate();
        w.enable_auto_approve();
        for require in [true, false] {
            w.set_printer(|p| p.safety.require_bed_clear = require);
            let cmd = w.standing_start();
            assert_accepted(&w.check(&mut gate, &cmd));
        }
    }
}

mod rule8_state {
    use super::*;

    fn not_idle_states() -> Vec<PrinterState> {
        vec![
            PrinterState::Offline,
            PrinterState::Preparing,
            PrinterState::Printing,
            PrinterState::Finishing,
            PrinterState::Busy,
            PrinterState::Error {
                code: "E1".into(),
                message: "heater".into(),
            },
        ]
    }

    #[test]
    fn start_requires_idle() {
        let mut w = World::new();
        let mut gate = World::gate();
        let mut states = not_idle_states();
        states.push(PrinterState::Paused {
            reason: PauseReason::Command,
        });
        for state in states {
            w.state = Some(state);
            let cmd = w.start();
            assert_rejected(
                &w.check(&mut gate, &cmd),
                Rule::PrinterState,
                RejectReason::PrinterNotIdle,
            );
        }
        // An unknown printer state is not idle.
        w.state = None;
        let cmd = w.start();
        assert_rejected(
            &w.check(&mut gate, &cmd),
            Rule::PrinterState,
            RejectReason::PrinterNotIdle,
        );
        w.state = Some(PrinterState::Idle);
        let cmd = w.start();
        assert_accepted(&w.check(&mut gate, &cmd));
    }

    #[test]
    fn heat_move_require_idle_or_paused() {
        let mut w = World::new();
        let mut gate = World::gate();
        for state in not_idle_states() {
            w.state = Some(state);
            for cmd in [w.heat(Heater::Bed, 60.0), w.home()] {
                assert_rejected(
                    &w.check(&mut gate, &cmd),
                    Rule::PrinterState,
                    RejectReason::PrinterNotIdle,
                );
            }
        }
        for state in [
            PrinterState::Idle,
            PrinterState::Paused {
                reason: PauseReason::Command,
            },
            PrinterState::Paused {
                reason: PauseReason::Runout,
            },
        ] {
            w.state = Some(state);
            let move_cmd = w.cmd(CommandBody::PrinterMove(refab_protocol::commands::Move {
                x_mm: Some(1.0),
                y_mm: None,
                z_mm: None,
                feedrate_mm_min: None,
            }));
            for cmd in [w.heat(Heater::Bed, 60.0), w.home(), move_cmd] {
                assert_accepted(&w.check(&mut gate, &cmd));
            }
        }
    }

    #[test]
    fn fault_pause_resume_without_human_token_rejected() {
        let mut w = World::new();
        let mut gate = World::gate();
        w.enable_auto_approve();
        for reason in [
            PauseReason::Runout,
            PauseReason::Thermal,
            PauseReason::Error,
            PauseReason::FailedPrint,
            PauseReason::Interrupted,
            PauseReason::Panel,
        ] {
            w.fault_pause(reason);
            // None.
            let cmd = w.resume(None);
            assert_rejected(
                &w.check(&mut gate, &cmd),
                Rule::Token,
                RejectReason::TokenInvalid,
            );
            // Standing, even with both auto-approve switches on.
            let mut claims = w.standing_claims();
            claims.bed_clear = None;
            let token = w.mint(claims);
            let cmd = w.resume(Some(token));
            assert_rejected(
                &w.check(&mut gate, &cmd),
                Rule::PrinterState,
                RejectReason::TokenInvalid,
            );
            // Human: passes.
            let token = w.human_resume_token();
            let cmd = w.resume(Some(token));
            assert_accepted(&w.check(&mut gate, &cmd));
        }
    }

    #[test]
    fn plain_pause_resume_needs_no_token() {
        let mut w = World::new();
        let mut gate = World::gate();
        w.fault_pause(PauseReason::Command);
        let cmd = w.resume(None);
        assert_accepted(&w.check(&mut gate, &cmd));
        // Nothing paused: nothing to resume.
        for state in not_idle_states().into_iter().chain([PrinterState::Idle]) {
            w.state = Some(state);
            let cmd = w.resume(None);
            assert_rejected(
                &w.check(&mut gate, &cmd),
                Rule::PrinterState,
                RejectReason::PrinterNotIdle,
            );
        }
    }
}

mod reasons {
    use super::*;
    use std::collections::BTreeMap;

    /// Produce every reason the gate gives, through the gate, and check the
    /// retryable/final split against the spec.
    #[test]
    fn retryable_vs_final_reasons_match_spec() {
        let mut seen: BTreeMap<&str, RejectReason> = BTreeMap::new();
        let mut gate = World::gate();

        let mut w = World::new();
        w.state = Some(PrinterState::Busy);
        let cmd = w.start();
        seen.insert(
            "printer_not_idle",
            w.check(&mut gate, &cmd).reason().unwrap(),
        );

        let mut w = World::new();
        w.offset = None;
        let cmd = w.home();
        seen.insert("clock_skew", w.check(&mut gate, &cmd).reason().unwrap());

        let mut w = World::new();
        w.sync = None;
        let cmd = w.home();
        seen.insert(
            "settings_not_synced",
            w.check(&mut gate, &cmd).reason().unwrap(),
        );

        let mut w = World::new();
        let cmd = w.cmd_at(rule1_expiry::w_body_heat(), at(0), at(700));
        seen.insert(
            "lifetime_too_long",
            w.check(&mut gate, &cmd).reason().unwrap(),
        );

        let mut w = World::new();
        let cmd = w.raw("G28");
        seen.insert("not_allowed", w.check(&mut gate, &cmd).reason().unwrap());

        let mut w = World::new();
        w.fault_pause(PauseReason::Runout);
        let cmd = w.resume(None);
        seen.insert("token_invalid", w.check(&mut gate, &cmd).reason().unwrap());

        let mut w = World::new();
        let cmd = w.standing_start();
        seen.insert(
            "auto_approve_not_allowed_locally",
            w.check(&mut gate, &cmd).reason().unwrap(),
        );

        let mut w = World::new();
        let cmd = w.heat(Heater::Nozzle, 300.0);
        seen.insert("over_cap", w.check(&mut gate, &cmd).reason().unwrap());

        let mut w = World::new();
        w.set_file("M500\n");
        let cmd = w.start();
        seen.insert("gcode_scan", w.check(&mut gate, &cmd).reason().unwrap());

        let w = World::new();
        seen.insert(
            "malformed",
            gate.reject_malformed(None, w.now).reason().unwrap(),
        );

        // Every reason, under its wire name.
        assert_eq!(seen.len(), RejectReason::ALL.len());
        for (name, reason) in &seen {
            assert_eq!(serde_json::to_value(reason).unwrap(), *name);
        }
        let retryable = ["printer_not_idle", "clock_skew", "settings_not_synced"];
        for (name, reason) in seen {
            assert_eq!(reason.is_retryable(), retryable.contains(&name), "{name}");
        }
    }
}

mod rule9_caps {
    use super::*;

    #[test]
    fn temp_over_user_cap_rejected() {
        let mut w = World::new();
        let mut gate = World::gate();
        // User caps 250/100; printer max 260/110.
        for cmd in [w.heat(Heater::Nozzle, 251.0), w.heat(Heater::Bed, 100.5)] {
            assert_rejected(
                &w.check(&mut gate, &cmd),
                Rule::TempCaps,
                RejectReason::OverCap,
            );
        }
    }

    #[test]
    fn temp_over_printer_max_rejected() {
        let mut w = World::new();
        let mut gate = World::gate();
        w.set_printer(|p| {
            p.safety.max_nozzle_c = None;
            p.safety.max_bed_c = None;
        });
        for cmd in [w.heat(Heater::Nozzle, 261.0), w.heat(Heater::Bed, 111.0)] {
            assert_rejected(
                &w.check(&mut gate, &cmd),
                Rule::TempCaps,
                RejectReason::OverCap,
            );
        }
        // The detected max counts too, when lower.
        w.set_printer(|p| p.capabilities.max_nozzle_c = Some(240));
        let cmd = w.heat(Heater::Nozzle, 245.0);
        assert_rejected(
            &w.check(&mut gate, &cmd),
            Rule::TempCaps,
            RejectReason::OverCap,
        );
    }

    #[test]
    fn at_cap_passes() {
        let mut w = World::new();
        let mut gate = World::gate();
        for cmd in [
            w.heat(Heater::Nozzle, 250.0),
            w.heat(Heater::Bed, 100.0),
            w.heat(Heater::Nozzle, 0.0),
        ] {
            assert_accepted(&w.check(&mut gate, &cmd));
        }
    }

    #[test]
    fn unknown_cap_refuses_heat_and_start() {
        let mut w = World::new();
        let mut gate = World::gate();
        w.set_printer(|p| {
            p.safety.max_nozzle_c = None;
            p.machine.max_nozzle_c = None;
        });
        let cmd = w.heat(Heater::Nozzle, 180.0);
        assert_rejected(
            &w.check(&mut gate, &cmd),
            Rule::TempCaps,
            RejectReason::OverCap,
        );
        let cmd = w.start();
        assert_rejected(
            &w.check(&mut gate, &cmd),
            Rule::TempCaps,
            RejectReason::OverCap,
        );
        // Turning a heater off is always fine.
        let cmd = w.heat(Heater::Nozzle, 0.0);
        assert_accepted(&w.check(&mut gate, &cmd));
        // No chamber cap exists in v0.
        let cmd = w.heat(Heater::Chamber, 40.0);
        assert_rejected(
            &w.check(&mut gate, &cmd),
            Rule::TempCaps,
            RejectReason::OverCap,
        );
        // Negative is not a temperature.
        let cmd = w.heat(Heater::Bed, -1.0);
        assert_rejected(
            &w.check(&mut gate, &cmd),
            Rule::TempCaps,
            RejectReason::OverCap,
        );
    }
}

mod rule10_scan {
    use super::*;

    #[test]
    fn hash_mismatch_rejected() {
        let mut w = World::new();
        let mut gate = World::gate();
        // The cached file changed after job.prepare.
        w.file = Some(b"G28\nM104 S200\n".to_vec());
        let cmd = w.start();
        assert_rejected(
            &w.check(&mut gate, &cmd),
            Rule::GcodeScan,
            RejectReason::GcodeScan,
        );
    }

    #[test]
    fn file_not_in_cache_rejected() {
        let mut w = World::new();
        let mut gate = World::gate();
        w.file = None;
        let cmd = w.start();
        assert_rejected(
            &w.check(&mut gate, &cmd),
            Rule::GcodeScan,
            RejectReason::GcodeScan,
        );
    }

    #[test]
    fn file_temps_over_cap_rejected() {
        for line in [
            "M104 S251",
            "M109 S251",
            "M140 S101",
            "M190 S101",
            "M141 S30",
        ] {
            let mut w = World::new();
            let mut gate = World::gate();
            w.set_file(&format!("G28\n{line}\nG1 X1\n"));
            let cmd = w.start();
            let v = w.check(&mut gate, &cmd);
            assert_rejected(&v, Rule::GcodeScan, RejectReason::GcodeScan);
            assert!(v.detail().unwrap().contains("line 2"), "{v}");
        }
    }

    #[test]
    fn opt_in_codes_need_raw_gcode_on() {
        for code in ["M500", "M502", "M303 E0 S200", "M112"] {
            let mut w = World::new();
            let mut gate = World::gate();
            w.set_file(&format!("G28\n{code}\n"));
            let cmd = w.start();
            assert_rejected(
                &w.check(&mut gate, &cmd),
                Rule::GcodeScan,
                RejectReason::GcodeScan,
            );
            w.set_printer(|p| p.safety.raw_gcode_allowed = true);
            let cmd = w.start();
            assert_accepted(&w.check(&mut gate, &cmd));
        }
        // Always refused, whatever the setting.
        let mut w = World::new();
        let mut gate = World::gate();
        w.set_printer(|p| p.safety.raw_gcode_allowed = true);
        w.set_file("G28\nM997\n");
        let cmd = w.start();
        assert_rejected(
            &w.check(&mut gate, &cmd),
            Rule::GcodeScan,
            RejectReason::GcodeScan,
        );
    }

    #[test]
    fn synced_auto_approve_limits_resolve_through_the_caps() {
        use crate::gate::synced_auto_approve_limits;
        let mut p = World::new().printer;
        // `null` stands for the cap (250/100).
        assert_eq!(synced_auto_approve_limits(&p), Some((250, 100)));
        p.auto_approve.max_nozzle_c = Some(220);
        p.auto_approve.max_bed_c = Some(120);
        assert_eq!(synced_auto_approve_limits(&p), Some((220, 100)));
        // A cap unknown: the limits are unknown, and the start is refused.
        p.safety.max_bed_c = None;
        p.machine.max_bed_c = None;
        assert_eq!(synced_auto_approve_limits(&p), None);
    }

    /// Scan `w`'s file the way the bridge core does before the check: under
    /// the policy `start_scan_policy` gives for `cmd` (G-07).
    fn pre_scan(w: &World, cmd: &Command) -> crate::PreScan {
        let config = SyncedConfig::from_sync(w.sync.as_ref().unwrap());
        let policy = crate::start_scan_policy(cmd, Some(&config)).unwrap();
        let sha = w.job.as_ref().unwrap().gcode_sha256.clone();
        let file = w.file.clone().unwrap();
        crate::PreScan {
            result: crate::scan_file(&mut &file[..], &sha, &policy),
            gcode_sha256: sha,
            policy,
        }
    }

    #[test]
    fn a_matching_pre_scan_stands_for_the_file() {
        let mut w = World::new();
        let mut gate = World::gate();
        let cmd = w.start();
        w.pre_scan = Some(pre_scan(&w, &cmd));
        // The file is not read again: not even needed.
        w.file = None;
        assert_accepted(&w.check(&mut gate, &cmd));

        // A pre-scan that failed fails the start.
        let mut w = World::new();
        w.set_file("G28\nM104 S251\n");
        let cmd = w.start();
        w.pre_scan = Some(pre_scan(&w, &cmd));
        let v = w.check(&mut gate, &cmd);
        assert_rejected(&v, Rule::GcodeScan, RejectReason::GcodeScan);
        assert!(v.detail().unwrap().contains("line 2"), "{v}");

        // Under a standing token, the token's own limits are in the policy.
        let mut w = World::new();
        w.enable_auto_approve();
        w.set_file("M104 S230\nM140 S90\nG28\n");
        let cmd = w.standing_start();
        w.pre_scan = Some(pre_scan(&w, &cmd));
        w.file = None;
        assert_accepted(&w.check(&mut gate, &cmd));
    }

    #[test]
    fn a_pre_scan_for_other_settings_or_another_file_is_refused() {
        // The caps changed after the scan: refused, even with the file there.
        let mut w = World::new();
        let mut gate = World::gate();
        let cmd = w.start();
        w.pre_scan = Some(pre_scan(&w, &cmd));
        w.set_printer(|p| p.safety.max_nozzle_c = Some(200));
        assert_rejected(
            &w.check(&mut gate, &cmd),
            Rule::GcodeScan,
            RejectReason::GcodeScan,
        );
        // Raw G-code turned off after the scan.
        let mut w = World::new();
        w.set_printer(|p| p.safety.raw_gcode_allowed = true);
        let cmd = w.start();
        w.pre_scan = Some(pre_scan(&w, &cmd));
        w.set_printer(|p| p.safety.raw_gcode_allowed = false);
        assert_rejected(
            &w.check(&mut gate, &cmd),
            Rule::GcodeScan,
            RejectReason::GcodeScan,
        );
        // Another file prepared since (and a start for it).
        let mut w = World::new();
        let cmd = w.start();
        w.pre_scan = Some(pre_scan(&w, &cmd));
        w.set_file("G28\nG1 X5\n");
        let cmd = w.start();
        assert_rejected(
            &w.check(&mut gate, &cmd),
            Rule::GcodeScan,
            RejectReason::GcodeScan,
        );
    }

    #[test]
    fn start_scan_policy_is_only_for_a_start_on_a_synced_printer() {
        let mut w = World::new();
        let config = SyncedConfig::from_sync(w.sync.as_ref().unwrap());
        let pause = w.pause();
        assert_eq!(crate::start_scan_policy(&pause, Some(&config)), None);
        let start = w.start();
        assert_eq!(crate::start_scan_policy(&start, None), None);
        let policy = crate::start_scan_policy(&start, Some(&config)).unwrap();
        assert_eq!(policy.limits.nozzle_c, Some(250));
        assert_eq!(policy.limits.bed_c, Some(100));
    }

    #[test]
    fn standing_token_file_temps_within_token_limits_pass() {
        let mut w = World::new();
        let mut gate = World::gate();
        w.enable_auto_approve();
        // Token limits 230/90.
        w.set_file("M104 S230\nM140 S90\nG28\n");
        let cmd = w.standing_start();
        assert_accepted(&w.check(&mut gate, &cmd));
    }
}

mod stop_direction {
    use super::*;
    use crate::ActionClass;

    #[test]
    fn stale_cancel_rejected() {
        let mut w = World::new();
        let mut gate = World::gate();
        w.state = Some(PrinterState::Printing);
        // A cancel for an earlier print, delivered late: expired.
        let body = CommandBody::JobCancel(JobRef { job_id: w.job_id() });
        let stale = w.cmd_at(body.clone(), at(-600), at(-540));
        assert_status(&w.check(&mut gate, &stale), AckStatus::Expired);
        // A cancel that already ran, delivered again: duplicate.
        let cancel = w.cmd(body);
        assert_accepted(&w.check(&mut gate, &cancel));
        w.now = at(10);
        assert_status(&w.check(&mut gate, &cancel), AckStatus::Duplicate);
        // Emergency stop and pause alike.
        let estop = w.cmd_at(
            CommandBody::PrinterEmergencyStop(Empty {}),
            at(-120),
            at(-60),
        );
        assert_status(&w.check(&mut gate, &estop), AckStatus::Expired);
        let pause = w.pause();
        assert_accepted(&w.check(&mut gate, &pause));
        assert_status(&w.check(&mut gate, &pause), AckStatus::Duplicate);
    }

    #[test]
    fn heater_off_allowed_while_printing_and_before_sync() {
        let mut w = World::new();
        let mut gate = World::gate();
        w.state = Some(PrinterState::Printing);
        w.sync = None;
        w.offset = None;
        for heater in [Heater::Nozzle, Heater::Bed, Heater::Chamber] {
            let off = w.heat(heater, 0.0);
            assert_eq!(ActionClass::of(off.body()), ActionClass::Stop);
            assert_accepted(&w.check(&mut gate, &off));
        }
        // With heat not in the allowed actions, and the caps unknown.
        w.set_printer(|p| {
            p.safety.allowed_remote_actions = vec![];
            p.safety.max_nozzle_c = None;
            p.machine.max_nozzle_c = None;
        });
        w.offset = Some(3600);
        let off = w.heat(Heater::Nozzle, 0.0);
        let off = w.cmd_at(off.body().clone(), at(3600), at(3660));
        assert_accepted(&w.check(&mut gate, &off));
        // Heating is still refused in the same situation.
        w.offset = Some(0);
        let on = w.heat(Heater::Nozzle, 1.0);
        assert_eq!(ActionClass::of(on.body()), ActionClass::Heat);
        assert!(!w.check(&mut gate, &on).is_accepted());
    }

    #[test]
    fn heater_off_still_expires() {
        let mut w = World::new();
        let mut gate = World::gate();
        w.state = Some(PrinterState::Printing);
        let body = w.heat(Heater::Nozzle, 0.0).body().clone();
        let stale = w.cmd_at(body.clone(), at(-120), at(-60));
        assert_status(&w.check(&mut gate, &stale), AckStatus::Expired);
        let too_long = w.cmd_at(body.clone(), at(0), at(601));
        assert_rejected(
            &w.check(&mut gate, &too_long),
            Rule::Expiry,
            RejectReason::LifetimeTooLong,
        );
        let off = w.cmd(body);
        assert_accepted(&w.check(&mut gate, &off));
        assert_status(&w.check(&mut gate, &off), AckStatus::Duplicate);
    }
}

mod printer_query {
    use super::*;
    use refab_protocol::commands::{PrinterQuery, QueryName};

    use crate::detection::{PRINTER_QUERY_LINES, QueryRefusal, check_printer_query};

    fn query(w: &mut World, query: QueryName) -> Command {
        w.cmd(CommandBody::PrinterQuery(PrinterQuery { query }))
    }

    #[test]
    fn query_needs_the_printer_idle_or_paused() {
        let mut w = World::new();
        let mut gate = World::gate();
        for state in [
            PrinterState::Idle,
            PrinterState::Paused {
                reason: PauseReason::Command,
            },
            PrinterState::Paused {
                reason: PauseReason::Panel,
            },
        ] {
            w.state = Some(state);
            for q in QueryName::ALL {
                let cmd = query(&mut w, q);
                assert_accepted(&w.check(&mut gate, &cmd));
            }
        }
        for state in rule8_state_not_idle() {
            w.state = Some(state);
            let cmd = query(&mut w, QueryName::Position);
            let v = w.check(&mut gate, &cmd);
            assert_rejected(&v, Rule::PrinterState, RejectReason::PrinterNotIdle);
            assert!(v.detail().unwrap().contains("printer query"), "{v}");
        }
        w.state = Some(PrinterState::Error {
            code: "firmware".into(),
            message: "halted".into(),
        });
        let cmd = query(&mut w, QueryName::Endstops);
        let v = w.check(&mut gate, &cmd);
        assert!(v.detail().unwrap().contains("in error (firmware)"), "{v}");
        // An unknown state is not idle.
        w.state = None;
        let cmd = query(&mut w, QueryName::Endstops);
        assert_rejected(
            &w.check(&mut gate, &cmd),
            Rule::PrinterState,
            RejectReason::PrinterNotIdle,
        );
    }

    fn rule8_state_not_idle() -> Vec<PrinterState> {
        vec![
            PrinterState::Offline,
            PrinterState::Preparing,
            PrinterState::Printing,
            PrinterState::Finishing,
            PrinterState::Busy,
        ]
    }

    #[test]
    fn query_needs_no_sync_clock_or_remote_action() {
        // It only reads: no `config.sync`, no clock offset and an empty
        // allowed set still let it through.
        let mut w = World::new();
        let mut gate = World::gate();
        w.set_printer(|p| p.safety.allowed_remote_actions = vec![]);
        w.offset = None;
        let cmd = query(&mut w, QueryName::Settings);
        assert_accepted(&w.check(&mut gate, &cmd));
        w.sync = None;
        let cmd = query(&mut w, QueryName::BedMesh);
        assert_accepted(&w.check(&mut gate, &cmd));
        // Expiry and dedupe still apply.
        assert_status(&w.check(&mut gate, &cmd), AckStatus::Duplicate);
    }

    #[test]
    fn printer_query_lines_are_exact_and_read_only() {
        let idle = Some(&PrinterState::Idle);
        let paused = PrinterState::Paused {
            reason: PauseReason::Command,
        };
        for line in PRINTER_QUERY_LINES {
            assert_eq!(check_printer_query(line, idle), Ok(()));
            assert_eq!(check_printer_query(line, Some(&paused)), Ok(()));
            assert_eq!(
                check_printer_query(line, Some(&PrinterState::Printing)),
                Err(QueryRefusal::PrinterNotIdle)
            );
            assert_eq!(
                check_printer_query(line, None),
                Err(QueryRefusal::PrinterNotIdle)
            );
        }
        for line in [
            "M114 ",
            "m114",
            "N1 M114*3",
            "M114 ; x",
            "M500",
            "M502",
            "G28",
            "M420 S1",
            "M851 Z-1",
            "M503 S0",
            "M112",
            "M104 S200",
            "",
        ] {
            assert!(
                matches!(
                    check_printer_query(line, idle),
                    Err(QueryRefusal::NotAQuery(_))
                ),
                "{line:?}"
            );
        }
    }
}
