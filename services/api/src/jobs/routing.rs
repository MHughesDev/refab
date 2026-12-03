//! The router (ADR-0046; configuration spec, "Routing rules"; jobs-api
//! spec, "Routing (M2)"). Pure: a function of the job's facts, each
//! printer's resolved settings and last reported state, the queue and the
//! local time, so the same inputs always give the same printer. The caller
//! ([`super::route`]) gathers the inputs; nothing here reads a database or a
//! clock, and nothing here approves: routing only chooses where a job would
//! run (rule 1).
//!
//! **Filter** (a printer failing any is not a candidate; the first it fails
//! is its reason): allow-list (left out silently), `disabled`, `offline`,
//! `error`, `needs_person`, `not_accepting`, the kill switch (nothing is
//! routed), the fit (`nozzle_unknown`, `nozzle_mismatch`,
//! `material_not_loaded`, `size_unknown`, `too_large`, `caps_unknown`,
//! `over_cap`) and, for a sliced job, the same slicing profile
//! (`not_same_profile`).
//!
//! **Order**, first difference wins: fewest jobs ahead; can start now;
//! least recently used (never used first); the printer ID. The approval
//! mode is not an input at all.

use refab_config::{ClockTime, QueueAccept, ResolvedPrinter, TimeWindow};
use refab_protocol::events::PrinterState;
use refab_protocol::{PrinterId, Sha256Hex};
use serde::Serialize;

/// Two nozzles match within this many mm (configuration spec, constraint 7).
pub const NOZZLE_TOLERANCE_MM: f64 = 0.01;

/// What the job is, as routing sees it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum JobAsk {
    /// A model not sliced yet: it will be sliced for the printer picked.
    Model {
        /// The material asked for; `None`: the printer's loaded material.
        material: Option<String>,
        /// The model's bounding box, mm; `None` for a STEP model (measured
        /// by the slicer).
        size_mm: Option<[f64; 3]>,
    },
    /// G-code already made (re-routing, or `request_print` with `best`).
    Sliced {
        /// From the G-code's comments, or `unknown`.
        material: String,
        /// Highest nozzle target, °C.
        nozzle_c: u16,
        /// Highest bed target, °C.
        bed_c: u16,
        /// The moves' extents, mm, if known.
        extents_mm: Option<[f64; 3]>,
        /// The nozzle it was sliced for, mm, if known.
        nozzle_diameter_mm: Option<f64>,
        /// The slicer profile it was made with; `None` for uploaded G-code,
        /// whose only candidate is `own_printer`.
        profile_sha256: Option<Sha256Hex>,
        /// The printer it is on now.
        own_printer: PrinterId,
    },
}

/// A printer of this install, as routing sees it.
#[derive(Clone, Debug)]
pub(crate) struct PrinterIn<'a> {
    /// The printer.
    pub printer_id: &'a PrinterId,
    /// Its name.
    pub name: &'a str,
    /// Its resolved settings.
    pub settings: &'a ResolvedPrinter,
    /// Its last reported state.
    pub state: &'a PrinterState,
    /// Its bridge is connected.
    pub bridge_online: bool,
    /// Held until a person confirms its identity (a network printer,
    /// `printers-api.md`, "Network printers (M2)").
    pub identity_held: bool,
    /// In the asking agent's allow-list (always for a person).
    pub allowed: bool,
    /// Its jobs that are past `ready` and not final, plus those `slicing`
    /// for it, the job being routed excluded.
    pub jobs_ahead: u32,
    /// When a job last finished on it (`completed`, `failed`,
    /// `cancelled`); `None`: never used.
    pub last_finished_at: Option<i64>,
    /// Its slicer profile's hash for this job's slicer, material and
    /// quality (constraint 8); `None` when it cannot be made.
    pub profile_sha256: Option<Sha256Hex>,
}

/// The routing inputs that are not about one printer.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Ask<'a> {
    /// The job.
    pub job: &'a JobAsk,
    /// A person queued it (`queue.accept: only_mine`).
    pub queued_by_person: bool,
    /// Never this printer (re-routing leaves the old one out).
    pub exclude: Option<&'a PrinterId>,
    /// The kill switch is engaged: nothing is routed.
    pub kill_switch: bool,
    /// The install's local time now, if its time zone is known.
    pub local_time: Option<ClockTime>,
}

/// One printer in the router's answer.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Candidate {
    /// The printer.
    pub printer_id: PrinterId,
    /// Its name.
    pub name: String,
    /// Passed every hard constraint.
    pub eligible: bool,
    /// The first hard constraint it failed; `None` when eligible.
    pub reason: Option<&'static str>,
    /// Jobs ahead of this one there.
    pub jobs_ahead: u32,
    /// Inside its schedule and outside quiet hours with no starts.
    pub can_start_now: bool,
    /// For the order only.
    #[serde(skip)]
    pub last_finished_at: Option<i64>,
}

/// The router's answer: the choice, and every printer the caller may see,
/// eligible ones first, each group in the router's order.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Route {
    /// The choice, or `None` when no printer qualifies.
    pub printer_id: Option<PrinterId>,
    /// Every printer the caller may see.
    pub candidates: Vec<Candidate>,
}

impl Route {
    /// `detail.printers` of `no_printer_available`: each printer with why it
    /// is not eligible.
    pub fn refusal_detail(&self) -> serde_json::Value {
        serde_json::json!({
            "printers": self
                .candidates
                .iter()
                .map(|c| serde_json::json!({
                    "printer_id": c.printer_id,
                    "name": c.name,
                    "reason": c.reason,
                }))
                .collect::<Vec<_>>(),
        })
    }
}

fn window_allows(window: Option<TimeWindow>, local: Option<ClockTime>, inside: bool) -> bool {
    match window {
        None => true,
        Some(w) => local.is_some_and(|t| w.contains(t) == inside),
    }
}

/// Can a job start on `p` now: inside `queue.schedule` (if set) and outside
/// quiet hours with `no_starts`. An unknown local time cannot hold either.
pub(crate) fn can_start_now(p: &ResolvedPrinter, local: Option<ClockTime>) -> bool {
    let quiet = p.quiet_hours.filter(|q| q.no_starts).map(|q| TimeWindow {
        start: q.start,
        end: q.end,
    });
    window_allows(p.queue.schedule, local, true) && window_allows(quiet, local, false)
}

/// A model fits as `slice` would fit it: as it is or turned by multiples
/// of 90°.
fn model_fits(size: [f64; 3], volume: refab_config::BuildVolume) -> bool {
    let [x, y, z] = size;
    crate::slicing::model::fit(
        crate::slicing::model::Size { x, y, z },
        [volume.x, volume.y, volume.z],
    )
    .is_some()
}

/// G-code's moves fit as they are: G-code is never turned.
fn extents_fit(e: [f64; 3], volume: refab_config::BuildVolume) -> bool {
    let [x, y, z] = e;
    x <= volume.x && y <= volume.y && z <= volume.z
}

fn same_material(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

/// The first hard constraint `p` fails for `ask`, or `None`.
pub(crate) fn first_failed(ask: &Ask<'_>, p: &PrinterIn<'_>) -> Option<&'static str> {
    let s = p.settings;
    if !s.identity.enabled {
        return Some("disabled");
    }
    if !p.bridge_online {
        return Some("offline");
    }
    match p.state {
        PrinterState::Offline => return Some("offline"),
        PrinterState::Error { .. } => return Some("error"),
        PrinterState::Paused { reason } if reason.is_fault() => return Some("needs_person"),
        _ => {}
    }
    // Constraint 4: held for a person, by a fault pause or an identity check.
    if p.identity_held {
        return Some("needs_person");
    }
    match s.queue.accept {
        QueueAccept::Yes => {}
        QueueAccept::OnlyMine if ask.queued_by_person => {}
        _ => return Some("not_accepting"),
    }
    if ask.kill_switch {
        return Some("suspended_by_kill_switch");
    }
    let profile = s.effective_profile();
    let nozzle = profile.values.nozzle_diameter_mm.value;
    let volume = profile.values.build_volume_mm.value;
    let loaded = &s.materials_loaded;
    match ask.job {
        JobAsk::Model { material, size_mm } => {
            if nozzle.is_none() {
                return Some("nozzle_unknown");
            }
            let material_ok = match material {
                Some(m) => loaded.iter().any(|l| same_material(&l.material, m)),
                None => !loaded.is_empty(),
            };
            if !material_ok {
                return Some("material_not_loaded");
            }
            let Some(volume) = volume else {
                return Some("size_unknown");
            };
            if size_mm.is_some_and(|size| !model_fits(size, volume)) {
                return Some("too_large");
            }
            if s.nozzle_cap_c().is_none() || s.bed_cap_c().is_none() {
                return Some("caps_unknown");
            }
            None
        }
        JobAsk::Sliced {
            material,
            nozzle_c,
            bed_c,
            extents_mm,
            nozzle_diameter_mm,
            profile_sha256,
            own_printer,
        } => {
            let Some(printer_mm) = nozzle else {
                return Some("nozzle_unknown");
            };
            if nozzle_diameter_mm.is_some_and(|job_mm| {
                let d = (job_mm - printer_mm).abs();
                d.is_nan() || d > NOZZLE_TOLERANCE_MM
            }) {
                return Some("nozzle_mismatch");
            }
            if !loaded.iter().any(|l| same_material(&l.material, material)) {
                return Some("material_not_loaded");
            }
            let Some(volume) = volume else {
                return Some("size_unknown");
            };
            if extents_mm.is_some_and(|e| !extents_fit(e, volume)) {
                return Some("too_large");
            }
            let (Some(nozzle_cap), Some(bed_cap)) = (s.nozzle_cap_c(), s.bed_cap_c()) else {
                return Some("caps_unknown");
            };
            if *nozzle_c > nozzle_cap || *bed_c > bed_cap {
                return Some("over_cap");
            }
            let same = match profile_sha256 {
                Some(h) => p.profile_sha256.as_ref() == Some(h),
                None => p.printer_id == own_printer,
            };
            if !same {
                return Some("not_same_profile");
            }
            None
        }
    }
}

/// Route `ask` over `printers`: the filter, then the order.
pub(crate) fn route(ask: &Ask<'_>, printers: &[PrinterIn<'_>]) -> Route {
    let mut candidates: Vec<Candidate> = printers
        .iter()
        .filter(|p| p.allowed && Some(p.printer_id) != ask.exclude)
        .map(|p| {
            let reason = first_failed(ask, p);
            Candidate {
                printer_id: p.printer_id.clone(),
                name: p.name.to_owned(),
                eligible: reason.is_none(),
                reason,
                jobs_ahead: p.jobs_ahead,
                can_start_now: can_start_now(p.settings, ask.local_time),
                last_finished_at: p.last_finished_at,
            }
        })
        .collect();
    candidates.sort_by(|a, b| {
        (!a.eligible)
            .cmp(&!b.eligible)
            .then(a.jobs_ahead.cmp(&b.jobs_ahead))
            .then((!a.can_start_now).cmp(&!b.can_start_now))
            .then(a.last_finished_at.cmp(&b.last_finished_at))
            .then(a.printer_id.as_str().cmp(b.printer_id.as_str()))
    });
    Route {
        printer_id: candidates
            .first()
            .filter(|c| c.eligible)
            .map(|c| c.printer_id.clone()),
        candidates,
    }
}

#[cfg(test)]
#[path = "routing_tests.rs"]
mod tests;
