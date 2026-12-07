//! The gate: the ten rules of the safety policy's "Bridge local gate
//! (layer 2)", run in order over a command, the local context and `now`.

use std::collections::BTreeMap;
use std::io::Read;

use refab_config::{LocalPrinterSettings, ResolvedPrinter, ack_current};
use refab_protocol::commands::SetTemperature;
use refab_protocol::events::{Heater, PrinterState};
use refab_protocol::token::{Approval, ApprovalClaims, BedClear, TokenError, TokenVerifier};
use refab_protocol::{
    AckStatus, AutoApproveLimits, Command, CommandBody, DeviceId, JobId, Lifetime,
    MAX_STANDING_LIFETIME_SECS, MessageId, RejectReason, Sha256Hex, Timestamp, UserId,
};

use crate::action::ActionClass;
use crate::config::{PrinterSettings, SyncedConfig};
use crate::dedupe::{DedupeKey, DedupeStore, RETENTION_SECS, StoreStart};
use crate::scan::{self, MotionLimits, ScanError, ScanPolicy, TempLimits};
use crate::verdict::{Rule, Verdict};

/// Largest clock offset from hub time at which physical commands may run, s
/// (rule 3, ADR-0016).
pub const MAX_CLOCK_OFFSET_SECS: i64 = 30;

/// Longest command lifetime, s (rule 1, ADR-0016). Fixed here, independent
/// of any setting.
pub const MAX_LIFETIME_SECS: i64 = 600;

/// The job the bridge has prepared (for `job.start`) or is running (for
/// `job.resume`): its ID and the SHA-256 from its `job.prepare`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedJob {
    /// The job.
    pub job_id: JobId,
    /// SHA-256 from `job.prepare`, checked when the file was cached.
    pub gcode_sha256: Sha256Hex,
}

/// The bridge's own auto-approve records for one printer (M2, ADR-0047;
/// bridge-hub protocol, "Auto-approve at the bridge (M2)"). The bridge core
/// keeps them on disk beside the dedupe store and passes them in; the gate
/// only reads them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StandingRecords {
    /// The last interruption the bridge saw on the printer (hub time), or
    /// `None` if it never saw one. A record that cannot be read is passed as
    /// an interruption at the bridge's start.
    pub interrupted_at: Option<Timestamp>,
    /// `standing` starts the bridge acked `accepted` on the printer in the
    /// last 24 hours; `None` when the count cannot be read, which refuses
    /// every standing token.
    pub standing_starts_24h: Option<u32>,
}

/// A `job.start`'s file scanned before the check, outside the caller's lock
/// on the gate (G-07: a stop never waits for a scan). Rule 10 takes its
/// result only when it was scanned for the job's SHA-256 under the very
/// policy the rule computes at check time (see [`start_scan_policy`]).
#[derive(Clone, Debug, PartialEq)]
pub struct PreScan {
    /// The SHA-256 the file was checked against.
    pub gcode_sha256: Sha256Hex,
    /// The policy it was scanned under.
    pub policy: ScanPolicy,
    /// What [`scan::scan_file`] said.
    pub result: Result<(), ScanError>,
}

/// What the bridge knows locally when a command arrives. The printer fields
/// are about the command's printer.
pub struct Context<'a> {
    /// This bridge's device ID.
    pub device_id: &'a DeviceId,
    /// The approval-token keys pinned at pairing.
    pub keys: &'a TokenVerifier,
    /// Measured hub time minus bridge time, s; `None` while unknown.
    pub clock_offset_s: Option<i64>,
    /// The last `config.sync`, parsed; `None` before the first one.
    pub config: Option<&'a SyncedConfig>,
    /// The printer's current state (with its pause reason); `None` when the
    /// bridge does not know the printer (treated as offline).
    pub printer_state: Option<&'a PrinterState>,
    /// The printer's bridge-local settings ("Allow auto-approve").
    pub local: LocalPrinterSettings,
    /// The printer's interruption record and standing-start count.
    pub standing: StandingRecords,
    /// The prepared job (start) or the running job (resume).
    pub job: Option<&'a PreparedJob>,
    /// The cached job file, for the scan on `job.start`. The gate only reads it.
    pub job_file: Option<&'a mut dyn Read>,
    /// The `job.start`'s file, already scanned. Used instead of `job_file`
    /// when it matches; when it does not, the start is refused.
    pub pre_scan: Option<&'a PreScan>,
}

/// The bridge local gate. Pure except for its dedupe store.
#[derive(Debug)]
pub struct Gate<S> {
    store: S,
    store_start: StoreStart,
    started_at: Timestamp,
    /// IDs the store failed to record, kept here so they still run once
    /// (stop-direction commands, which a store failure never blocks).
    unrecorded: BTreeMap<MessageId, Timestamp>,
}

type RuleResult<T = ()> = Result<T, Verdict>;

fn reject(rule: Rule, reason: RejectReason, detail: impl Into<String>) -> Verdict {
    Verdict::rejected(rule, reason, detail)
}

/// `now` on the bridge clock, moved to hub time when the offset is known.
fn shifted(t: Timestamp, offset: Option<i64>) -> Timestamp {
    match offset {
        None | Some(0) => t,
        Some(offset) => t.checked_add_seconds(offset).unwrap_or(if offset > 0 {
            Timestamp::MAX
        } else {
            Timestamp::MIN
        }),
    }
}

impl<S: DedupeStore> Gate<S> {
    /// A gate over `store`. `store_start` says whether the store's earlier
    /// content was loaded; `started_at` is when the bridge started (bridge
    /// clock).
    pub fn new(store: S, store_start: StoreStart, started_at: Timestamp) -> Self {
        Gate {
            store,
            store_start,
            started_at,
            unrecorded: BTreeMap::new(),
        }
    }

    /// The store.
    pub fn store(&self) -> &S {
        &self.store
    }

    /// The store, by value (e.g. to reopen it in a test).
    pub fn into_store(self) -> S {
        self.store
    }

    /// Check `command` against every rule, in order, and record its ID.
    /// `now` is the bridge's clock; with a known offset the gate works in
    /// hub time.
    pub fn check(&mut self, command: &Command, mut ctx: Context<'_>, now: Timestamp) -> Verdict {
        let verdict = match self.evaluate(command, &mut ctx, now) {
            Ok(()) => Verdict::accepted(),
            Err(verdict) => verdict,
        };
        if verdict.status() == AckStatus::Duplicate {
            return verdict;
        }
        // Executed and rejected IDs alike are kept (ADR-0016).
        match self
            .store
            .record(DedupeKey::Command(command.id().clone()), now)
        {
            Ok(()) => verdict,
            Err(_) => {
                // Kept in memory instead, so it still runs at most once here.
                self.unrecorded
                    .retain(|_, seen| seen.seconds_until(now) < RETENTION_SECS);
                self.unrecorded.insert(command.id().clone(), now);
                // A store failure never blocks stopping (expiry bounds any
                // replay); anything else fails closed.
                if verdict.is_accepted() && ActionClass::of(command.body()) != ActionClass::Stop {
                    Verdict::duplicate("the dedupe store cannot record the ID; not executed")
                } else {
                    verdict
                }
            }
        }
    }

    /// A command that did not parse, with the ID read from it where
    /// possible: acked `rejected`, `malformed` (final). The ID is recorded.
    pub fn reject_malformed(&mut self, id: Option<&MessageId>, now: Timestamp) -> Verdict {
        if let Some(id) = id {
            let _ = self.store.record(DedupeKey::Command(id.clone()), now);
        }
        Verdict::malformed()
    }

    fn evaluate(&mut self, cmd: &Command, ctx: &mut Context<'_>, now: Timestamp) -> RuleResult {
        let hub_now = shifted(now, ctx.clock_offset_s);
        let class = ActionClass::of(cmd.body());

        rule1_expiry(cmd, hub_now)?;
        self.rule2_dedupe(cmd, class, ctx.clock_offset_s)?;
        rule3_clock(class, ctx.clock_offset_s)?;
        let settings = rule4_synced(class, cmd, ctx.config)?;
        rule5_allowed(class, settings)?;
        let token = self.rule6_token(cmd, ctx, hub_now, now)?;
        rule7_bed_clear(cmd, settings, &ctx.local, ctx.standing, token, hub_now)?;
        rule8_state(class, ctx.printer_state, token)?;
        rule9_caps(cmd, settings)?;
        rule10_scan(cmd, settings, token, ctx)?;
        Ok(())
    }

    /// The bridge's start on the hub clock: the lost-store cutoff.
    fn lost_cutoff(&self, offset: Option<i64>) -> Option<Timestamp> {
        match self.store_start {
            StoreStart::Loaded => None,
            StoreStart::Lost => Some(shifted(self.started_at, offset)),
        }
    }

    /// Rule 2. A store that was lost or cannot be read fails closed, except
    /// for stop-direction commands: a store failure never blocks stopping.
    fn rule2_dedupe(&self, cmd: &Command, class: ActionClass, offset: Option<i64>) -> RuleResult {
        let stop = class == ActionClass::Stop;
        if self.unrecorded.contains_key(cmd.id()) {
            return Err(Verdict::duplicate("command ID seen before"));
        }
        if let Some(cutoff) = self.lost_cutoff(offset)
            && cmd.ts() < cutoff
            && !stop
        {
            return Err(Verdict::duplicate(
                "the dedupe store was lost and the command is older than the bridge's start",
            ));
        }
        match self.store.contains(&DedupeKey::Command(cmd.id().clone())) {
            Ok(false) => Ok(()),
            Ok(true) => Err(Verdict::duplicate("command ID seen before")),
            Err(_) if stop => Ok(()),
            Err(_) => Err(Verdict::duplicate(
                "the dedupe store cannot be read; cannot prove the command is new",
            )),
        }
    }

    /// Rule 6: on `job.start`, and on `job.resume` after a fault.
    fn rule6_token<'c>(
        &mut self,
        cmd: &'c Command,
        ctx: &Context<'_>,
        hub_now: Timestamp,
        now: Timestamp,
    ) -> RuleResult<Option<&'c ApprovalClaims>> {
        let invalid = |detail: &str| reject(Rule::Token, RejectReason::TokenInvalid, detail);
        let (job_id, token) = match cmd.body() {
            CommandBody::JobStart(start) => (&start.job_id, Some(&start.token)),
            CommandBody::JobResume(resume) => {
                let after_fault = matches!(
                    ctx.printer_state,
                    Some(PrinterState::Paused { reason }) if reason.is_fault()
                );
                if !after_fault {
                    return Ok(None);
                }
                (&resume.job_id, resume.token.as_ref())
            }
            _ => return Ok(None),
        };
        let token = token.ok_or_else(|| invalid("approval token missing"))?;
        let claims = token.verify(ctx.keys).map_err(|e| match e {
            TokenError::UnknownKey => invalid("token signed with a key that is not pinned"),
            TokenError::BadSignature => invalid("token signature does not verify"),
            _ => invalid("token lifetime out of bounds"),
        })?;
        if &claims.device_id != ctx.device_id {
            return Err(invalid("token is for another bridge"));
        }
        if Some(&claims.printer_id) != cmd.printer_id() {
            return Err(invalid("token is for another printer"));
        }
        let job = ctx
            .job
            .ok_or_else(|| invalid("no prepared job on this printer"))?;
        if &claims.job_id != job_id || &job.job_id != job_id {
            return Err(invalid("token is for another job"));
        }
        if claims.gcode_sha256 != job.gcode_sha256 {
            return Err(invalid(
                "token's G-code hash does not match the prepared file",
            ));
        }
        if claims.is_expired_at(hub_now) {
            return Err(invalid("token expired"));
        }
        if matches!(claims.approval, Approval::Standing { .. })
            && claims.lifetime_secs() > MAX_STANDING_LIFETIME_SECS
        {
            return Err(invalid("standing token lifetime over 120 s"));
        }
        if let Some(cutoff) = self.lost_cutoff(ctx.clock_offset_s)
            && claims.issued_at < cutoff
        {
            return Err(invalid(
                "the dedupe store was lost and the token is older than the bridge's start",
            ));
        }
        let key = DedupeKey::Token(claims.token_id.clone());
        match self.store.contains(&key) {
            Ok(false) => {}
            Ok(true) => return Err(invalid("token used before")),
            Err(_) => return Err(invalid("the dedupe store cannot be read")),
        }
        // Each token starts at most one print: it is spent now, whatever the
        // later rules decide.
        self.store
            .record(key, now)
            .map_err(|_| invalid("the dedupe store cannot record the token"))?;
        Ok(Some(claims))
    }
}

/// Rule 1: not expired; lifetime at most 600 s. Every command.
fn rule1_expiry(cmd: &Command, hub_now: Timestamp) -> RuleResult {
    if cmd.is_expired_at(hub_now) {
        return Err(Verdict::expired("command expired"));
    }
    match cmd.lifetime() {
        Lifetime::Valid(d) if d.as_secs() as i64 <= MAX_LIFETIME_SECS => Ok(()),
        Lifetime::NotPositive => Err(Verdict::expired("command born expired")),
        _ => Err(reject(
            Rule::Expiry,
            RejectReason::LifetimeTooLong,
            "command lifetime over 600 s",
        )),
    }
}

/// Rule 3: heat, move, start, resume (and raw G-code) need a known offset
/// within 30 s. Stop-direction commands are never refused for skew.
fn rule3_clock(class: ActionClass, offset: Option<i64>) -> RuleResult {
    if !class.is_physical() {
        return Ok(());
    }
    match offset {
        None => Err(reject(
            Rule::Clock,
            RejectReason::ClockSkew,
            "clock offset from hub time unknown",
        )),
        Some(o) if o.unsigned_abs() > MAX_CLOCK_OFFSET_SECS as u64 => Err(reject(
            Rule::Clock,
            RejectReason::ClockSkew,
            format!("clock offset {o} s is over 30 s"),
        )),
        Some(_) => Ok(()),
    }
}

/// Rule 4: physical commands (and camera, whose allow-list comes with the
/// sync) need synced settings for the printer. Returns them, or `None` when
/// the command needs none. An unknown printer is rule 5's.
fn rule4_synced<'a>(
    class: ActionClass,
    cmd: &Command,
    config: Option<&'a SyncedConfig>,
) -> RuleResult<Option<PrinterSettings<'a>>> {
    if !class.is_physical() && class != ActionClass::Camera {
        return Ok(None);
    }
    let not_synced = |detail: &str| {
        reject(
            Rule::SyncedSettings,
            RejectReason::SettingsNotSynced,
            detail,
        )
    };
    let config = config.ok_or_else(|| not_synced("no config.sync received yet"))?;
    let Some(printer) = cmd.printer_id() else {
        return Ok(Some(PrinterSettings::Unknown));
    };
    match config.printer(printer) {
        PrinterSettings::NotSynced => Err(not_synced(
            "the printer's settings in the last config.sync are not valid",
        )),
        other => Ok(Some(other)),
    }
}

/// The synced settings, once rule 5 has made sure they exist.
fn synced<'a>(settings: Option<PrinterSettings<'a>>) -> Option<&'a ResolvedPrinter> {
    match settings {
        Some(PrinterSettings::Synced(p)) => Some(p),
        _ => None,
    }
}

/// Rule 5: the command type is in the printer's allowed remote actions; raw
/// G-code only with `safety.raw_gcode_allowed`. Stop-direction and
/// housekeeping commands are always allowed.
fn rule5_allowed(class: ActionClass, settings: Option<PrinterSettings<'_>>) -> RuleResult {
    let not_allowed = |detail: &str| reject(Rule::AllowedSet, RejectReason::NotAllowed, detail);
    // A query only reads: it is no remote action (a printer the bridge does
    // not know is the core's refusal, `not_allowed`).
    if matches!(
        class,
        ActionClass::Stop | ActionClass::Manage | ActionClass::Query
    ) {
        return Ok(());
    }
    let printer = synced(settings).ok_or_else(|| not_allowed("unknown printer"))?;
    if class == ActionClass::RawGcode {
        return if printer.safety.raw_gcode_allowed {
            Ok(())
        } else {
            Err(not_allowed("raw G-code is off for this printer"))
        };
    }
    match class.remote_action() {
        Some(action) if printer.safety.allowed_remote_actions.contains(&action) => Ok(()),
        _ => Err(not_allowed("not in the printer's allowed remote actions")),
    }
}

/// Rule 7 (`job.start`): a `standing` token needs the cloud mode and the
/// local opt-in, and from M2 (ADR-0047) the bridge's own checks of the
/// acknowledgment, the agent and the daily count; a required bed-clear needs
/// a person's per-print confirmation, or a `standing` token that passed
/// those checks.
fn rule7_bed_clear(
    cmd: &Command,
    settings: Option<PrinterSettings<'_>>,
    local: &LocalPrinterSettings,
    records: StandingRecords,
    token: Option<&ApprovalClaims>,
    hub_now: Timestamp,
) -> RuleResult {
    let (CommandBody::JobStart(_), Some(claims), Some(printer)) =
        (cmd.body(), token, synced(settings))
    else {
        return Ok(());
    };
    let standing = matches!(claims.approval, Approval::Standing { .. });
    if standing && !printer.auto_approve_in_effect(local) {
        let detail = if local.allow_auto_approve {
            "standing token, but the last config.sync does not have the printer in auto_approve"
        } else {
            "standing token, but \"Allow auto-approve\" is not ticked on this bridge"
        };
        return Err(reject(
            Rule::BedClear,
            RejectReason::AutoApproveNotAllowedLocally,
            detail,
        ));
    }
    if let Approval::Standing {
        ack_by_user,
        ack_at,
        limits,
    } = &claims.approval
    {
        standing_checks(printer, records, ack_by_user, *ack_at, limits, hub_now).map_err(
            |detail| {
                reject(
                    Rule::BedClear,
                    RejectReason::AutoApproveNotAllowedLocally,
                    detail,
                )
            },
        )?;
    }
    if printer.safety.require_bed_clear
        && !standing
        && !matches!(claims.bed_clear, Some(BedClear::Confirmed { .. }))
    {
        return Err(reject(
            Rule::BedClear,
            RejectReason::TokenInvalid,
            "the printer requires a per-print bed-clear confirmation",
        ));
    }
    Ok(())
}

/// The bridge's own checks of a `standing` token (ADR-0047; gate rule 7,
/// "From M2"), each against what the bridge itself holds: the last
/// `config.sync` and its own records. `Err` names the check that failed.
fn standing_checks(
    printer: &ResolvedPrinter,
    records: StandingRecords,
    ack_by_user: &UserId,
    ack_at: Timestamp,
    limits: &AutoApproveLimits,
    hub_now: Timestamp,
) -> Result<(), &'static str> {
    let a = &printer.auto_approve;
    let synced = a
        .bed_clear_ack
        .as_ref()
        .ok_or("the last config.sync carries no standing acknowledgment")?;
    if synced.user != *ack_by_user || synced.at != ack_at {
        return Err("the token's acknowledgment is not the one in the last config.sync");
    }
    // `hub_now` is the bridge's estimate of hub time (rule 3 allows it to
    // be up to 30 s off), so an acknowledgment just written can look up to
    // that much in the future; one further ahead does not hold.
    let ahead = ack_at.unix_seconds() - hub_now.unix_seconds();
    if ahead > MAX_CLOCK_OFFSET_SECS {
        return Err("the standing acknowledgment is dated after hub time");
    }
    let judged_at = if ahead > 0 { ack_at } else { hub_now };
    if !ack_current(synced, judged_at) {
        return Err("the standing acknowledgment is 7 days old or more");
    }
    if records.interrupted_at.is_some_and(|i| ack_at <= i) {
        return Err(
            "the standing acknowledgment is older than the last interruption on this printer",
        );
    }
    if !a.allowed_agents.contains(&limits.agent_id) {
        return Err("the token's agent is not on the synced auto-approve list");
    }
    match records.standing_starts_24h {
        None => Err("the count of standing starts cannot be read"),
        Some(n) if n >= a.max_jobs_per_day => {
            Err("the printer has had its most standing starts in the last 24 hours")
        }
        Some(_) => Ok(()),
    }
}

/// Rule 8: idle for a start; idle or paused for heat, move and raw G-code;
/// paused for a resume, and after a fault a `human` token.
fn rule8_state(
    class: ActionClass,
    state: Option<&PrinterState>,
    token: Option<&ApprovalClaims>,
) -> RuleResult {
    let not_idle = |detail: &str| reject(Rule::PrinterState, RejectReason::PrinterNotIdle, detail);
    let state = state.unwrap_or(&PrinterState::Offline);
    match class {
        ActionClass::Start => match state {
            PrinterState::Idle => Ok(()),
            _ => Err(not_idle("a start needs the printer idle")),
        },
        ActionClass::Heat | ActionClass::Move | ActionClass::RawGcode => match state {
            PrinterState::Idle | PrinterState::Paused { .. } => Ok(()),
            _ => Err(not_idle("needs the printer idle or paused")),
        },
        ActionClass::Query => match state {
            PrinterState::Idle | PrinterState::Paused { .. } => Ok(()),
            other => Err(not_idle(&format!(
                "a printer query needs the printer idle or paused; it is {}",
                crate::detection::state_name(other)
            ))),
        },
        ActionClass::Resume => match state {
            PrinterState::Paused { reason } if reason.is_fault() => match token {
                Some(claims) if claims.approval.is_human() => Ok(()),
                _ => Err(reject(
                    Rule::PrinterState,
                    RejectReason::TokenInvalid,
                    "resuming after a fault needs a person's approval",
                )),
            },
            PrinterState::Paused { .. } => Ok(()),
            _ => Err(not_idle("nothing is paused")),
        },
        ActionClass::Stop | ActionClass::Camera | ActionClass::Manage => Ok(()),
    }
}

fn caps(printer: &ResolvedPrinter) -> TempLimits {
    TempLimits {
        nozzle_c: printer.nozzle_cap_c(),
        bed_c: printer.bed_cap_c(),
        chamber_c: None,
    }
}

/// The lowest of the known values.
fn lowest(values: &[Option<f64>]) -> Option<f64> {
    values.iter().flatten().copied().reduce(f64::min)
}

/// The printer's motion limits for Klipper's `SET_VELOCITY_LIMIT`
/// (ADR-0050): the lower of what the printer reported for X and Y and the
/// machine profile's value, where known. Either only lowers the limit.
fn motion(printer: &ResolvedPrinter) -> MotionLimits {
    let xy = |l: &Option<refab_config::AxisLimits>| l.map(|l| l.x.min(l.y));
    MotionLimits {
        max_velocity_mm_s: lowest(&[
            xy(&printer.capabilities.max_feedrate_mm_s),
            printer.machine.max_speed_mm_s.map(f64::from),
        ]),
        max_accel_mm_s2: lowest(&[
            xy(&printer.capabilities.max_accel_mm_s2),
            printer.machine.max_accel_mm_s2.map(f64::from),
        ]),
    }
}

/// The scan's policy for `printer` with temperature `limits`.
fn policy(printer: &ResolvedPrinter, limits: TempLimits, opt_in: bool) -> ScanPolicy {
    ScanPolicy {
        limits,
        opt_in,
        allowed_macros: Vec::new(),
        motion: motion(printer),
    }
    .with_allowed_macros(&printer.safety.allowed_macros)
}

/// Rule 9: requested temperatures within the caps. A start needs both caps
/// known; a raw line is checked like a file line.
fn rule9_caps(cmd: &Command, settings: Option<PrinterSettings<'_>>) -> RuleResult {
    let over = |detail: String| reject(Rule::TempCaps, RejectReason::OverCap, detail);
    let Some(printer) = synced(settings) else {
        return Ok(());
    };
    let limits = caps(printer);
    match cmd.body() {
        CommandBody::PrinterSetTemperature(SetTemperature {
            heater, target_c, ..
        }) => {
            let (cap, name) = match heater {
                Heater::Nozzle => (limits.nozzle_c, "nozzle"),
                Heater::Bed => (limits.bed_c, "bed"),
                Heater::Chamber => (limits.chamber_c, "chamber"),
            };
            let target = *target_c;
            if !target.is_finite() || target < 0.0 {
                return Err(over(format!("{name} target is not a temperature")));
            }
            match cap {
                _ if target == 0.0 => Ok(()),
                None => Err(over(format!("{name} cap unknown"))),
                Some(cap) if target > f64::from(cap) => {
                    Err(over(format!("{name} {target} °C is over the {cap} °C cap")))
                }
                Some(_) => Ok(()),
            }
        }
        CommandBody::JobStart(_) => match (limits.nozzle_c, limits.bed_c) {
            (Some(_), Some(_)) => Ok(()),
            _ => Err(over("nozzle or bed cap unknown".into())),
        },
        CommandBody::PrinterGcode(raw) => {
            // Rule 5 has already required raw G-code on.
            let policy = policy(printer, limits, true);
            match scan::check_line(raw.line.as_str().as_bytes(), &policy) {
                Ok(()) => Ok(()),
                Err(v) if v.is_temperature() => Err(over(v.to_string())),
                Err(v) => Err(reject(
                    Rule::GcodeScan,
                    RejectReason::NotAllowed,
                    v.to_string(),
                )),
            }
        }
        _ => Ok(()),
    }
}

/// The printer's synced auto-approve temperature limits (nozzle, bed): each
/// `null` limit stands for its cap, and each limit is clamped to its cap.
/// `None` when a cap is unknown.
pub(crate) fn synced_auto_approve_limits(printer: &ResolvedPrinter) -> Option<(u16, u16)> {
    let nozzle_cap = printer.nozzle_cap_c()?;
    let bed_cap = printer.bed_cap_c()?;
    let a = &printer.auto_approve;
    Some((
        a.max_nozzle_c.map_or(nozzle_cap, |v| v.min(nozzle_cap)),
        a.max_bed_c.map_or(bed_cap, |v| v.min(bed_cap)),
    ))
}

/// The policy rule 10 scans a `job.start`'s file under, with the token's
/// claims as they stand unverified (G-07): what to scan with before the
/// check. `None` when the command is not a start, or the printer or its
/// limits are unknown (the check refuses those anyway). Rule 10 computes it
/// again from the verified claims and uses a [`PreScan`] only if it is the
/// same.
pub fn start_scan_policy(command: &Command, config: Option<&SyncedConfig>) -> Option<ScanPolicy> {
    let CommandBody::JobStart(start) = command.body() else {
        return None;
    };
    let PrinterSettings::Synced(printer) = config?.printer(command.printer_id()?) else {
        return None;
    };
    start_policy(printer, Some(start.token.unverified_claims())).ok()
}

/// Rule 10's policy for a start on `printer` with the token's claims.
fn start_policy(
    printer: &ResolvedPrinter,
    token: Option<&ApprovalClaims>,
) -> Result<ScanPolicy, String> {
    let mut limits = caps(printer);
    if let Some(ApprovalClaims {
        approval: Approval::Standing {
            limits: token_limits,
            ..
        },
        ..
    }) = token
    {
        // The bridge's own auto-approve limits, from the last config.sync, so
        // a token minted with looser limits is still caught.
        let (nozzle, bed) = synced_auto_approve_limits(printer)
            .ok_or("the printer's auto-approve temperature limits are unknown")?;
        limits.nozzle_c = Some(nozzle.min(token_limits.max_nozzle_c));
        limits.bed_c = Some(bed.min(token_limits.max_bed_c));
    }
    Ok(policy(printer, limits, printer.safety.raw_gcode_allowed))
}

/// Rule 10 (`job.start`): scan the cached job file, or take the scan done
/// before the check when it was done for this file under this policy.
fn rule10_scan(
    cmd: &Command,
    settings: Option<PrinterSettings<'_>>,
    token: Option<&ApprovalClaims>,
    ctx: &mut Context<'_>,
) -> RuleResult {
    let scan_fail = |detail: String| reject(Rule::GcodeScan, RejectReason::GcodeScan, detail);
    let (CommandBody::JobStart(_), Some(printer), Some(job)) =
        (cmd.body(), synced(settings), ctx.job)
    else {
        return Ok(());
    };
    let policy = start_policy(printer, token).map_err(scan_fail)?;
    if let Some(pre) = ctx.pre_scan {
        if pre.gcode_sha256 != job.gcode_sha256 || pre.policy != policy {
            return Err(scan_fail(
                "the file was scanned for other settings or another file".into(),
            ));
        }
        return pre.result.clone().map_err(|e| scan_fail(e.to_string()));
    }
    let file = ctx
        .job_file
        .as_mut()
        .ok_or_else(|| scan_fail("the job file is not in the cache".into()))?;
    scan::scan_file(&mut **file, &job.gcode_sha256, &policy).map_err(|e| scan_fail(e.to_string()))
}
