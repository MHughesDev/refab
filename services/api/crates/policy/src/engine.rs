//! The layer-1 checks, in the spec's order (safety policy, "Server policy
//! (layer 1)"). Each check is its own function; [`decide`] runs them in
//! order and the first that does not pass decides.

use refab_config::{AgentGrant, ApprovalMode, BuildVolume, GrantScope};

use refab_protocol::events::{Heater, PrinterState};

use crate::action::{Action, HumanApproval, JobFacts, StartRequest};
use crate::decision::{Check, Decision, Grounds, Outcome};
use crate::facts::{Actor, InstallFacts, PrinterFacts, PrinterRef, Request, Via, state_name};
use crate::reason::{Reason, UnknownFact};

/// [`decide`], then the auto-approve confirmation rule (ADR-0037; safety
/// policy, "Setting classes"): a start the policy would allow under a
/// `standing` approval is `needs_human` (`unconfirmed_setup_value`, naming
/// the key) while a policy-relied set-up value (`refab_config::
/// POLICY_RELIED_SETUP_KEYS`) was last written by an agent and no person has
/// confirmed it since. `unconfirmed` lists the printer's keys whose current
/// value is an agent's with no confirmation; the API reads them from the
/// settings marks. A person's approval, and every other outcome, is
/// unchanged: under `always_ask` the approval card shows the value's source
/// and approving confirms it.
pub fn decide_with_setup_marks(req: &Request<'_>, unconfirmed: &[&str]) -> Decision {
    confirm_setup_values(decide(req), unconfirmed)
}

/// The confirmation rule on its own, applied to a decision already made.
pub fn confirm_setup_values(decision: Decision, unconfirmed: &[&str]) -> Decision {
    if !matches!(decision.outcome, Outcome::Allow(Grounds::Standing { .. })) {
        return decision;
    }
    match refab_config::POLICY_RELIED_SETUP_KEYS
        .iter()
        .find(|k| unconfirmed.contains(k))
    {
        Some(key) => Decision::needs_human(
            Check::ApprovalMode,
            Reason::UnconfirmedSetupValue {
                key: (*key).to_owned(),
            },
        ),
        None => decision,
    }
}

/// Decide one request: `allow`, `needs_human` or `refuse`, with the reason
/// and the check that decided it.
pub fn decide(req: &Request<'_>) -> Decision {
    if let Err(r) = check_actor(req.actor) {
        return Decision::refuse(Check::Actor, r);
    }
    if let Err(r) = check_scopes(req) {
        return Decision::refuse(Check::Scopes, r);
    }
    let printer = match check_allow_list(req) {
        Ok(p) => p,
        Err(r) => return Decision::refuse(Check::AllowList, r),
    };
    let mut ask = None;
    if let Some(p) = printer {
        if let Err(r) = check_schedule(req, p) {
            return Decision::refuse(Check::Schedule, r);
        }
        match check_fit(req, p) {
            Ok(a) => ask = a,
            Err(r) => return Decision::refuse(Check::Fit, r),
        }
    }
    check_approval_mode(req, printer, ask)
}

// ---------------------------------------------------------------- 1. actor

/// Check 1: A person (the tray, or a paired phone that has not been
/// removed), or an agent grant that is not revoked. There are no accounts
/// (ADR-0028): every credential the API accepts is of this install.
pub(crate) fn check_actor(actor: &Actor) -> Result<(), Reason> {
    match actor {
        Actor::Unauthenticated => Err(Reason::Unauthenticated),
        Actor::Person {
            via: Via::Phone { removed: true },
            user,
        } => Err(Reason::PhoneRemoved { user: user.clone() }),
        Actor::Agent(grant) if grant.revoked => Err(Reason::GrantRevoked {
            agent: grant.agent_id.clone(),
        }),
        Actor::Person { .. } | Actor::Agent(_) => Ok(()),
    }
}

// ---------------------------------------------------------------- 2. scopes

/// The scopes in effect for an agent (ADR-0059): the install's access
/// level's, none if its grant is revoked, `view` only if the grant is
/// suspended or while the kill switch is engaged.
pub fn effective_scopes(grant: &AgentGrant, install: &InstallFacts) -> Vec<GrantScope> {
    refab_config::effective_scopes(
        install.agent_access,
        grant.revoked,
        grant.suspended || install.kill_switch,
    )
}

/// An agent needs `scope` in effect: the access level gives it
/// (`missing_scope`) and the kill switch has not suspended it.
pub(crate) fn require_scope(
    grant: &AgentGrant,
    install: &InstallFacts,
    scope: GrantScope,
) -> Result<(), Reason> {
    if !install.agent_access.allows(scope) {
        return Err(Reason::MissingScope { scope });
    }
    if !effective_scopes(grant, install).contains(&scope) {
        return Err(Reason::SuspendedByKillSwitch { scope });
    }
    Ok(())
}

/// Check 2: The grant's effective scopes hold the action's scope; a
/// human-only action is refused to every agent. A person holds every scope,
/// but a tray-only action is refused to a paired phone.
fn check_scopes(req: &Request<'_>) -> Result<(), Reason> {
    match req.actor {
        Actor::Agent(grant) => match req.action.required_scope() {
            Ok(scope) => require_scope(grant, req.install, scope),
            Err(action) => Err(Reason::HumanOnly { action }),
        },
        Actor::Person {
            via: Via::Phone { .. },
            ..
        } => match req.action {
            Action::HumanOnly(action) if action.is_tray_only() => {
                Err(Reason::TrayOnly { action: *action })
            }
            _ => Ok(()),
        },
        Actor::Person { via: Via::Tray, .. } | Actor::Unauthenticated => Ok(()),
    }
}

// ---------------------------------------------------------------- 3. allow-list

/// Check 3: The printer exists on this install. Every agent reaches every
/// printer (ADR-0059: grants have no printer list).
fn check_allow_list<'a>(req: &Request<'a>) -> Result<Option<PrinterFacts<'a>>, Reason> {
    let p = match req.printer {
        PrinterRef::NotNamed if req.action.needs_printer() => {
            return Err(Reason::PrinterRequired);
        }
        PrinterRef::NotNamed => return Ok(None),
        PrinterRef::NotOnInstall(id) => {
            return Err(Reason::PrinterNotOnInstall {
                printer: id.clone(),
            });
        }
        PrinterRef::OnInstall(p) => p,
    };
    Ok(Some(p))
}

// ---------------------------------------------------------------- 4. enabled, state, schedule

/// Check 4: A physical action needs the printer enabled; heat, move, raw
/// G-code and a printer query need it idle or paused; a resume needs it paused; a start needs the
/// schedule and quiet hours to allow it now. Turning a heater off is
/// stop-direction (not physical): allowed in any state.
fn check_schedule(req: &Request<'_>, p: PrinterFacts<'_>) -> Result<(), Reason> {
    let s = p.settings;
    if req.action.is_physical() && !s.identity.enabled {
        return Err(Reason::PrinterDisabled);
    }
    match req.action {
        Action::SetTemperature { .. } if req.action.is_heater_off() => {}
        Action::SetTemperature { .. }
        | Action::Home
        | Action::Move
        | Action::RawGcode
        | Action::Query => {
            if !matches!(p.state, PrinterState::Idle | PrinterState::Paused { .. }) {
                return Err(Reason::PrinterNotIdleOrPaused {
                    state: state_name(p.state),
                });
            }
        }
        Action::Resume { .. } => {
            if !matches!(p.state, PrinterState::Paused { .. }) {
                return Err(Reason::NotPaused {
                    state: state_name(p.state),
                });
            }
        }
        Action::Start(_) => {
            let local = req.install.local_time(req.now);
            if let Some(window) = s.queue.schedule {
                let local = local.ok_or(Reason::TimeZoneUnknown {
                    limit: "queue.schedule",
                })?;
                if !window.contains(local) {
                    return Err(Reason::OutsideSchedule { window, local });
                }
            }
            if let Some(q) = s.quiet_hours.filter(|q| q.no_starts) {
                let local = local.ok_or(Reason::TimeZoneUnknown {
                    limit: "quiet_hours",
                })?;
                let window = refab_config::TimeWindow {
                    start: q.start,
                    end: q.end,
                };
                if window.contains(local) {
                    return Err(Reason::QuietHours { window, local });
                }
            }
        }
        _ => {}
    }
    Ok(())
}

// ---------------------------------------------------------------- 5. fit

/// Check 5: The action is allowed on the printer and within its caps; a job fits
/// it. `Ok(Some(reason))`: nothing is refused, but a person must look
/// (a material not loaded, or a fact not known).
fn check_fit(req: &Request<'_>, p: PrinterFacts<'_>) -> Result<Option<Reason>, Reason> {
    let s = p.settings;
    if let Some(action) = req.action.remote_action()
        && !s.safety.allowed_remote_actions.contains(&action)
    {
        return Err(Reason::ActionNotAllowed { action });
    }
    match req.action {
        Action::RawGcode if !s.safety.raw_gcode_allowed => Err(Reason::RawGcodeOff),
        Action::SetTemperature { heater, target_c } => {
            heater_target_fits(p, *heater, *target_c).map(|()| None)
        }
        Action::Start(start) => job_fits(p, &start.job),
        _ => Ok(None),
    }
}

fn cap_of(p: PrinterFacts<'_>, heater: Heater) -> Option<u16> {
    match heater {
        Heater::Nozzle => p.settings.nozzle_cap_c(),
        Heater::Bed => p.settings.bed_cap_c(),
        // No chamber cap exists in v0 settings: unknown, so no heating.
        Heater::Chamber => None,
    }
}

fn heater_target_fits(p: PrinterFacts<'_>, heater: Heater, target_c: f64) -> Result<(), Reason> {
    if !target_c.is_finite() || target_c < 0.0 {
        return Err(Reason::InvalidTarget { heater });
    }
    if target_c == 0.0 {
        return Ok(());
    }
    let cap_c = cap_of(p, heater).ok_or(Reason::CapUnknown { heater })?;
    if target_c > f64::from(cap_c) {
        return Err(Reason::OverCap {
            heater,
            value_c: target_c,
            cap_c,
        });
    }
    Ok(())
}

/// Two nozzle diameters are the same within this many mm (check 5).
pub const NOZZLE_TOLERANCE_MM: f64 = 1e-3;

/// The nozzle diameter check 5 reads: the person's `machine` value.
pub fn printer_nozzle_mm(settings: &refab_config::ResolvedPrinter) -> Option<f64> {
    settings.machine.nozzle_diameter_mm
}

/// Do a job's and a printer's nozzle diameters match (check 5)?
pub fn nozzles_match(job_mm: f64, printer_mm: f64) -> bool {
    let diff = (job_mm - printer_mm).abs();
    !(diff.is_nan() || diff > NOZZLE_TOLERANCE_MM)
}

fn build_volume(p: PrinterFacts<'_>) -> Option<BuildVolume> {
    printer_build_volume(p.settings)
}

/// The build volume check 5 reads: the smaller of the machine profile's
/// and the detected one, per axis, where known.
pub fn printer_build_volume(settings: &refab_config::ResolvedPrinter) -> Option<BuildVolume> {
    match (
        settings.machine.build_volume_mm,
        settings.capabilities.build_volume_mm,
    ) {
        (Some(a), Some(b)) => Some(BuildVolume {
            x: a.x.min(b.x),
            y: a.y.min(b.y),
            z: a.z.min(b.z),
        }),
        (a, b) => a.or(b),
    }
}

fn same_material(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

fn job_fits(p: PrinterFacts<'_>, job: &JobFacts) -> Result<Option<Reason>, Reason> {
    let s = p.settings;
    for (heater, value) in [(Heater::Nozzle, job.nozzle_c), (Heater::Bed, job.bed_c)] {
        let cap_c = cap_of(p, heater).ok_or(Reason::CapUnknown { heater })?;
        if value > cap_c {
            return Err(Reason::OverCap {
                heater,
                value_c: f64::from(value),
                cap_c,
            });
        }
    }

    // Refusals first; the first fact a person must look at is kept.
    let mut ask = None;
    let mut note = |r: Reason| {
        ask.get_or_insert(r);
    };

    match (job.nozzle_diameter_mm, printer_nozzle_mm(s)) {
        (Some(job_mm), Some(printer_mm)) => {
            if !nozzles_match(job_mm, printer_mm) {
                return Err(Reason::NozzleMismatch { job_mm, printer_mm });
            }
        }
        (None, _) => note(Reason::Unknown {
            fact: UnknownFact::JobNozzle,
        }),
        (Some(_), None) => note(Reason::Unknown {
            fact: UnknownFact::PrinterNozzle,
        }),
    }

    match (job.extents_mm, build_volume(p)) {
        (Some(j), Some(v)) => {
            for (axis, job_mm, max_mm) in [('x', j.x, v.x), ('y', j.y, v.y), ('z', j.z, v.z)] {
                if job_mm.is_nan() || job_mm > max_mm {
                    return Err(Reason::TooLarge {
                        axis,
                        job_mm,
                        max_mm,
                    });
                }
            }
        }
        (None, _) => note(Reason::Unknown {
            fact: UnknownFact::JobSize,
        }),
        (Some(_), None) => note(Reason::Unknown {
            fact: UnknownFact::PrinterBuildVolume,
        }),
    }

    let loaded = &s.materials_loaded;
    if loaded.is_empty() {
        note(Reason::Unknown {
            fact: UnknownFact::LoadedMaterial,
        });
    } else if !loaded
        .iter()
        .any(|l| same_material(&l.material, &job.material))
    {
        note(Reason::MaterialNotLoaded {
            material: job.material.clone(),
            loaded: loaded.iter().map(|l| l.material.clone()).collect(),
        });
    }
    Ok(ask)
}

// ---------------------------------------------------------------- 6. approval mode

/// The person behind a start or resume: the person asking (tray or paired
/// phone), or a person's approval passed in for an agent's request.
fn person<'a>(req: &'a Request<'_>, approval: &'a Option<HumanApproval>) -> Option<HumanApproval> {
    match req.actor {
        Actor::Person { user, .. } => Some(HumanApproval {
            by_user: user.clone(),
            at: req.now,
        }),
        _ => approval.clone(),
    }
}

/// Check 6: A start or a fault resume is allowed with a person's approval;
/// otherwise a start is auto-approved only within every limit, and a fault
/// resume always needs a person. Everything else is allowed by now.
fn check_approval_mode(
    req: &Request<'_>,
    printer: Option<PrinterFacts<'_>>,
    ask: Option<Reason>,
) -> Decision {
    match (req.action, printer) {
        (Action::Start(start), Some(p)) => start_approval(req, p, start, ask),
        (Action::Resume { human_approval }, Some(p)) => resume_approval(req, p, human_approval),
        _ => Decision::allow(Check::ApprovalMode, Grounds::Permitted),
    }
}

fn start_approval(
    req: &Request<'_>,
    p: PrinterFacts<'_>,
    start: &StartRequest,
    ask: Option<Reason>,
) -> Decision {
    if let Some(h) = person(req, &start.human_approval) {
        return Decision::allow(
            Check::ApprovalMode,
            Grounds::Person {
                by_user: h.by_user,
                at: h.at,
                confirm_bed_clear: p.settings.safety.require_bed_clear,
            },
        );
    }
    if let Some(r) = ask {
        return Decision::needs_human(Check::Fit, r);
    }
    let Actor::Agent(grant) = req.actor else {
        // A person always has a person's approval; anything else asks one.
        return Decision::needs_human(Check::ApprovalMode, Reason::AlwaysAsk);
    };
    match auto_approve(req, p, &start.job, grant) {
        Ok(grounds) => Decision::allow(Check::ApprovalMode, grounds),
        Err(r) => Decision::needs_human(Check::ApprovalMode, r),
    }
}

/// A resume after a fault needs a person in every approval mode; after a
/// plain pause the `control` scope (check 2) is enough.
fn resume_approval(
    req: &Request<'_>,
    p: PrinterFacts<'_>,
    human_approval: &Option<HumanApproval>,
) -> Decision {
    let PrinterState::Paused { reason } = p.state else {
        // Check 4 refused anything else; never allow a resume of a printer
        // that is not paused.
        return Decision::refuse(
            Check::Schedule,
            Reason::NotPaused {
                state: state_name(p.state),
            },
        );
    };
    if !reason.is_fault() {
        return Decision::allow(Check::ApprovalMode, Grounds::Permitted);
    }
    match person(req, human_approval) {
        Some(h) => Decision::allow(
            Check::ApprovalMode,
            Grounds::Person {
                by_user: h.by_user,
                at: h.at,
                confirm_bed_clear: false,
            },
        ),
        None => Decision::needs_human(Check::ApprovalMode, Reason::FaultResume { reason: *reason }),
    }
}

/// Auto-approve (ADR-0023, ADR-0047; safety policy, "When a start needs no
/// person (M2)"), in the spec's order: the printer is in `auto_approve` with
/// an acknowledgment less than 7 days old (1, 2); the bridge's local opt-in
/// is ticked (3); the agent is on its list (4); the material, temperatures
/// and estimated time are inside the limits (5); the local hour is inside
/// the allowed hours (6); fewer than `max_jobs_per_day` standing starts in
/// the last 24 hours (7). Check 8 (unconfirmed set-up values) is
/// [`confirm_setup_values`]. Any miss names the rule and falls back to a
/// person.
fn auto_approve(
    req: &Request<'_>,
    p: PrinterFacts<'_>,
    job: &JobFacts,
    grant: &AgentGrant,
) -> Result<Grounds, Reason> {
    let s = p.settings;
    let a = &s.auto_approve;
    if s.approval_mode != ApprovalMode::AutoApprove {
        return Err(Reason::AlwaysAsk);
    }
    let ack = a
        .bed_clear_ack
        .as_ref()
        .ok_or(Reason::AutoApproveAckMissing)?;
    if !refab_config::ack_current(ack, req.now) {
        return Err(Reason::AutoApproveAckExpired { at: ack.at });
    }
    if !p.local.allow_auto_approve || !s.auto_approve_in_effect(p.local) {
        return Err(Reason::AutoApproveNotAllowedLocally);
    }
    if !a.allowed_agents.contains(&grant.agent_id) {
        return Err(Reason::AgentNotAutoApproved {
            agent: grant.agent_id.clone(),
        });
    }
    if req.install.kill_switch {
        // Unreachable: the kill switch suspends `print` (check 2). Never a
        // standing approval while it is engaged, whatever the caller did.
        return Err(Reason::SuspendedByKillSwitch {
            scope: GrantScope::Print,
        });
    }
    let limits = s
        .standing_limits(&grant.agent_id)
        .ok_or(Reason::CapUnknown {
            heater: if s.nozzle_cap_c().is_none() {
                Heater::Nozzle
            } else {
                Heater::Bed
            },
        })?;

    if !limits
        .materials
        .iter()
        .any(|m| same_material(m, &job.material))
    {
        return Err(Reason::MaterialNotAutoApproved {
            material: job.material.clone(),
            allowed: limits.materials.clone(),
        });
    }
    for (heater, value_c, limit_c) in [
        (Heater::Nozzle, job.nozzle_c, limits.max_nozzle_c),
        (Heater::Bed, job.bed_c, limits.max_bed_c),
    ] {
        if value_c > limit_c {
            return Err(Reason::OverAutoApproveTemp {
                heater,
                value_c,
                limit_c,
            });
        }
    }
    let duration_s = job.duration_s.ok_or(Reason::DurationUnknown)?;
    if duration_s > limits.max_duration_s {
        return Err(Reason::OverAutoApproveDuration {
            value_s: duration_s,
            limit_s: limits.max_duration_s,
        });
    }
    if let Some(window) = a.allowed_hours {
        let local = req
            .install
            .local_time(req.now)
            .ok_or(Reason::TimeZoneUnknown {
                limit: "auto_approve.allowed_hours",
            })?;
        if !window.contains(local) {
            return Err(Reason::OutsideAllowedHours { window, local });
        }
    }
    if p.standing_starts_24h >= a.max_jobs_per_day {
        return Err(Reason::DailyLimitReached {
            count: p.standing_starts_24h,
            limit: a.max_jobs_per_day,
        });
    }
    Ok(Grounds::Standing {
        ack: ack.clone(),
        limits,
    })
}
