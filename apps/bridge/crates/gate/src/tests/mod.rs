//! Gate tests: one module per rule (`rules`), the scenario tests of the
//! safety policy's "Required test cases" (`scenarios`), and the fixture they
//! share. The scanner's own tests are in `scan_tests.rs`, the stores' in
//! `dedupe.rs`.

mod auto_approve;
mod klipper;
mod rules;
mod scenarios;

use refab_config::sync::config_sync;
use refab_config::{
    ApprovalMode, BedClearAck, LocalPrinterSettings, ResolvedBridge, ResolvedPrinter,
};
use refab_protocol::commands::{ConfigSync, Empty, JobRef, JobResume, JobStart, SetTemperature};
use refab_protocol::events::{Heater, PauseReason, PrinterState};
use refab_protocol::ids::KeyId;
use refab_protocol::token::{
    Approval, ApprovalClaims, ApprovalToken, AutoApproveLimits, BedClear, TokenKeySet, TokenSigner,
    TokenVerifier,
};
use refab_protocol::{
    AccountId, AgentId, Command, CommandBody, DeviceId, JobId, MessageId, PrinterId, RejectReason,
    Sha256Hex, Timestamp, TokenId, UserId,
};
use std::sync::atomic::{AtomicU64, Ordering};

use sha2::{Digest, Sha256};

use crate::config::SyncedConfig;
use crate::dedupe::{DedupeStore, MemoryStore, StoreStart};
use crate::gate::{Context, Gate, PreparedJob, StandingRecords};
use crate::verdict::{Rule, Verdict};

/// 2026-12-02T12:00:00Z, the tests' "now".
const T0: i64 = 1_796_212_800;

fn at(seconds: i64) -> Timestamp {
    Timestamp::from_unix_seconds(T0 + seconds).unwrap()
}

const CROCKFORD: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// A valid ULID made from `n`.
fn ulid(n: u128) -> String {
    let mut s = String::from("01JD7X8K3M");
    for i in (0..16).rev() {
        s.push(CROCKFORD[((n >> (i * 5)) & 31) as usize] as char);
    }
    s
}

/// A slicer-like job file within the default caps.
const GOOD_FILE: &str = "; generated\nM140 S60\nM104 S200\nM190 S60\nM109 S200\nG28\n\
                         G1 Z0.3 F3000\nG1 X10 Y10 E5 F1500\nM107\nM104 S0\nM140 S0\nM84\n";

fn sha(bytes: &[u8]) -> Sha256Hex {
    let hex: String = Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Sha256Hex::parse(&hex).unwrap()
}

/// Test-only signing key, derived from a one-byte pattern. Never use it
/// anywhere else.
fn test_only_signer(kid: &str, fill: u8) -> TokenSigner {
    TokenSigner::from_secret_bytes(KeyId::parse(kid).unwrap(), &[fill; 32])
}

/// Everything the bridge knows locally, with defaults that pass every rule:
/// clock in sync, settings synced, printer idle, file prepared, caps
/// 250 °C nozzle (printer max 260) and 100 °C bed (printer max 110),
/// bed-clear required, `always_ask`.
struct World {
    signer: TokenSigner,
    unpinned: TokenSigner,
    keys: TokenVerifier,
    device: DeviceId,
    account: AccountId,
    user: UserId,
    agent: AgentId,
    printer_id: PrinterId,
    printer: ResolvedPrinter,
    /// `None`: no `config.sync` yet.
    sync: Option<ConfigSync>,
    local: LocalPrinterSettings,
    /// The bridge's own interruption record and standing-start count.
    standing: StandingRecords,
    state: Option<PrinterState>,
    job: Option<PreparedJob>,
    file: Option<Vec<u8>>,
    /// The start's file scanned before the check (G-07).
    pre_scan: Option<crate::PreScan>,
    offset: Option<i64>,
    now: Timestamp,
}

impl World {
    fn new() -> Self {
        let signer = test_only_signer("test-only-key-1", 7);
        let unpinned = test_only_signer("test-only-key-2", 9);
        let keys = TokenKeySet {
            keys: vec![signer.public_key()],
        }
        .verifier()
        .unwrap();
        let printer_id = PrinterId::parse(&format!("prn_{}", ulid(1))).unwrap();
        let mut printer = ResolvedPrinter::default();
        printer.machine.max_nozzle_c = Some(260);
        printer.machine.max_bed_c = Some(110);
        printer.safety.max_nozzle_c = Some(250);
        printer.safety.max_bed_c = Some(100);
        let job_id = JobId::parse(&format!("job_{}", ulid(1))).unwrap();
        let file = GOOD_FILE.as_bytes().to_vec();
        let mut world = World {
            signer,
            unpinned,
            keys,
            device: DeviceId::parse(&format!("dev_{}", ulid(1))).unwrap(),
            account: AccountId::parse(&format!("acc_{}", ulid(1))).unwrap(),
            user: UserId::parse(&format!("usr_{}", ulid(1))).unwrap(),
            agent: AgentId::parse(&format!("agt_{}", ulid(1))).unwrap(),
            printer_id,
            printer,
            sync: None,
            local: LocalPrinterSettings::default(),
            standing: StandingRecords {
                interrupted_at: None,
                standing_starts_24h: Some(0),
            },
            state: Some(PrinterState::Idle),
            job: Some(PreparedJob {
                job_id,
                gcode_sha256: sha(&file),
            }),
            file: Some(file),
            pre_scan: None,
            offset: Some(0),
            now: at(0),
        };
        world.sync_now();
        world
    }

    /// A gate whose store was loaded, started an hour ago.
    fn gate() -> Gate<MemoryStore> {
        Gate::new(MemoryStore::new(), StoreStart::Loaded, at(-3600))
    }

    /// Send `config.sync` with the current printer settings.
    fn sync_now(&mut self) {
        self.sync = Some(config_sync(
            1,
            &ResolvedBridge::default(),
            &[(self.printer_id.clone(), self.printer.clone())],
        ));
    }

    /// Change the printer settings and sync them.
    fn set_printer(&mut self, change: impl FnOnce(&mut ResolvedPrinter)) {
        change(&mut self.printer);
        self.sync_now();
    }

    /// Replace the job file (and prepare it with its own hash).
    fn set_file(&mut self, text: &str) {
        let bytes = text.as_bytes().to_vec();
        self.job.as_mut().unwrap().gcode_sha256 = sha(&bytes);
        self.file = Some(bytes);
    }

    fn job_id(&self) -> JobId {
        self.job.as_ref().unwrap().job_id.clone()
    }

    /// A number never handed out before in this test process, so IDs are
    /// unique across worlds.
    fn fresh(&mut self) -> u128 {
        static NEXT: AtomicU64 = AtomicU64::new(1000);
        u128::from(NEXT.fetch_add(1, Ordering::Relaxed))
    }

    fn msg_id(&mut self) -> MessageId {
        let n = self.fresh();
        MessageId::parse(&format!("cmd_{}", ulid(n))).unwrap()
    }

    /// A command sent now, expiring in 60 s.
    fn cmd(&mut self, body: CommandBody) -> Command {
        let (ts, exp) = (self.now, self.now.checked_add_seconds(60).unwrap());
        self.cmd_at(body, ts, exp)
    }

    fn cmd_at(&mut self, body: CommandBody, ts: Timestamp, expires_at: Timestamp) -> Command {
        let printer = match body.scope() {
            refab_protocol::Scope::Device => None,
            _ => Some(self.printer_id.clone()),
        };
        Command::new(self.msg_id(), ts, expires_at, printer, body).unwrap()
    }

    /// Human approval with a per-print bed-clear confirmation, issued now,
    /// valid 5 minutes.
    fn human_claims(&mut self) -> ApprovalClaims {
        let n = self.fresh();
        let job = self.job.clone().unwrap();
        ApprovalClaims {
            token_id: TokenId::parse(&format!("tok_{}", ulid(n))).unwrap(),
            account_id: self.account.clone(),
            device_id: self.device.clone(),
            printer_id: self.printer_id.clone(),
            job_id: job.job_id,
            gcode_sha256: job.gcode_sha256,
            approval: Approval::Human {
                by_user: self.user.clone(),
                at: self.now,
            },
            bed_clear: Some(BedClear::Confirmed {
                by_user: self.user.clone(),
                at: self.now,
            }),
            issued_at: self.now,
            expires_at: self.now.checked_add_seconds(300).unwrap(),
        }
    }

    /// Standing approval with the standing acknowledgment and limits
    /// 230 °C nozzle, 90 °C bed.
    fn standing_claims(&mut self) -> ApprovalClaims {
        let mut claims = self.human_claims();
        let ack_at = at(-86_400);
        claims.approval = Approval::Standing {
            ack_by_user: self.user.clone(),
            ack_at,
            limits: AutoApproveLimits {
                agent_id: self.agent.clone(),
                materials: vec!["PLA".into()],
                max_nozzle_c: 230,
                max_bed_c: 90,
                max_duration_s: 4 * 3600,
            },
        };
        claims.bed_clear = Some(BedClear::StandingAck {
            by_user: self.user.clone(),
            at: ack_at,
        });
        // A standing token lives at most 120 s (ADR-0047).
        claims.expires_at = self.now.checked_add_seconds(120).unwrap();
        claims
    }

    fn mint(&self, claims: ApprovalClaims) -> ApprovalToken {
        ApprovalToken::mint(claims, &self.signer).unwrap()
    }

    fn start_with(&mut self, token: ApprovalToken) -> Command {
        let body = CommandBody::JobStart(JobStart {
            job_id: self.job_id(),
            token,
        });
        self.cmd(body)
    }

    /// `job.start` with a valid human token.
    fn start(&mut self) -> Command {
        let claims = self.human_claims();
        let token = self.mint(claims);
        self.start_with(token)
    }

    /// `job.start` with a valid standing token.
    fn standing_start(&mut self) -> Command {
        let claims = self.standing_claims();
        let token = self.mint(claims);
        self.start_with(token)
    }

    fn resume(&mut self, token: Option<ApprovalToken>) -> Command {
        let body = CommandBody::JobResume(JobResume {
            job_id: self.job_id(),
            token,
        });
        self.cmd(body)
    }

    /// A human token for a resume (no bed-clear: the print is on the bed).
    fn human_resume_token(&mut self) -> ApprovalToken {
        let mut claims = self.human_claims();
        claims.bed_clear = None;
        self.mint(claims)
    }

    fn pause(&mut self) -> Command {
        let body = CommandBody::JobPause(JobRef {
            job_id: self.job_id(),
        });
        self.cmd(body)
    }

    fn cancel(&mut self) -> Command {
        let body = CommandBody::JobCancel(JobRef {
            job_id: self.job_id(),
        });
        self.cmd(body)
    }

    fn estop(&mut self) -> Command {
        self.cmd(CommandBody::PrinterEmergencyStop(Empty {}))
    }

    fn heat(&mut self, heater: Heater, target_c: f64) -> Command {
        self.cmd(CommandBody::PrinterSetTemperature(SetTemperature {
            heater,
            index: 0,
            target_c,
        }))
    }

    fn home(&mut self) -> Command {
        self.cmd(CommandBody::PrinterHome(refab_protocol::commands::Home {
            axes: vec![refab_protocol::commands::Axis::X],
        }))
    }

    fn raw(&mut self, line: &str) -> Command {
        self.cmd(CommandBody::PrinterGcode(
            refab_protocol::commands::RawGcode {
                line: refab_protocol::GcodeLine::parse(line).unwrap(),
            },
        ))
    }

    /// Cloud mode `auto_approve` with the acknowledgment and this agent, and
    /// the local opt-in ticked.
    fn enable_auto_approve(&mut self) {
        let (user, printer, agent) = (
            self.user.clone(),
            self.printer_id.clone(),
            self.agent.clone(),
        );
        self.set_printer(|p| {
            p.approval_mode = ApprovalMode::AutoApprove;
            p.auto_approve.allowed_agents = vec![agent];
            p.auto_approve.bed_clear_ack = Some(BedClearAck {
                user,
                printer,
                at: at(-86_400),
            });
        });
        self.local.allow_auto_approve = true;
    }

    fn fault_pause(&mut self, reason: PauseReason) {
        self.state = Some(PrinterState::Paused { reason });
    }

    /// Run the gate over `cmd` with this world as its context.
    fn check<S: DedupeStore>(&self, gate: &mut Gate<S>, cmd: &Command) -> Verdict {
        let config = self.sync.as_ref().map(SyncedConfig::from_sync);
        let mut file: Option<&[u8]> = self.file.as_deref();
        let ctx = Context {
            device_id: &self.device,
            keys: &self.keys,
            clock_offset_s: self.offset,
            config: config.as_ref(),
            printer_state: self.state.as_ref(),
            local: self.local.clone(),
            standing: self.standing,
            job: self.job.as_ref(),
            job_file: file.as_mut().map(|f| f as &mut dyn std::io::Read),
            pre_scan: self.pre_scan.as_ref(),
        };
        gate.check(cmd, ctx, self.now)
    }
}

#[track_caller]
fn assert_accepted(v: &Verdict) {
    assert!(v.is_accepted(), "expected accepted, got {v}");
}

#[track_caller]
fn assert_rejected(v: &Verdict, rule: Rule, reason: RejectReason) {
    assert_eq!(
        (v.rule(), v.reason()),
        (Some(rule), Some(reason)),
        "got {v}"
    );
}

#[track_caller]
fn assert_status(v: &Verdict, status: refab_protocol::AckStatus) {
    assert_eq!(v.status(), status, "got {v}");
}

#[test]
fn fixture_passes_every_rule() {
    let mut w = World::new();
    let mut gate = World::gate();
    for cmd in [
        w.start(),
        w.cancel(),
        w.pause(),
        w.estop(),
        w.heat(Heater::Nozzle, 200.0),
        w.home(),
    ] {
        assert_accepted(&w.check(&mut gate, &cmd));
    }
    w.fault_pause(PauseReason::Command);
    let resume = w.resume(None);
    assert_accepted(&w.check(&mut gate, &resume));
}

/// Only `dedupe.rs` (the file store) may touch the file system; nothing reads
/// a clock or opens a socket (ADR-0018).
#[test]
fn pure_modules_do_no_io() {
    let pure = [
        ("action.rs", include_str!("../action.rs")),
        ("config.rs", include_str!("../config.rs")),
        ("gate.rs", include_str!("../gate.rs")),
        ("klipper.rs", include_str!("../klipper.rs")),
        ("lib.rs", include_str!("../lib.rs")),
        ("scan.rs", include_str!("../scan.rs")),
        ("verdict.rs", include_str!("../verdict.rs")),
    ];
    let forbidden = [
        "std::fs",
        "std::net",
        "std::process",
        "std::env",
        "std::thread",
        "SystemTime",
        "Instant",
        "File::",
        "tokio",
    ];
    for (name, source) in pure {
        for word in forbidden {
            assert!(!source.contains(word), "{name} uses {word}");
        }
    }
    let dedupe = include_str!("../dedupe.rs");
    for word in ["std::net", "SystemTime", "Instant", "tokio"] {
        assert!(!dedupe.contains(word), "dedupe.rs uses {word}");
    }
}
