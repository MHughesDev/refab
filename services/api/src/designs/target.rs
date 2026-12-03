//! The target printer (`photos-to-cad.md`, "The target printer"): the
//! intake's printer if the person chose one, else the install's printer
//! with the largest build volume; none when no printer's build volume is
//! known. Resolved when each build starts, from the printer's effective
//! profile, so a version records what it was built against.

use refab_config::ResolvedPrinter;
use refab_protocol::PrinterId;
use refab_protocol::worker::tasks::{Size, Target, TargetChosen};
use serde_json::{Map, Value, json};

use crate::config::{self, Target as SettingsTarget};
use crate::error::ServiceError;
use crate::fleet;
use crate::state::AppState;

/// Without a saved value for the material: the hole clearance, mm.
pub const DEFAULT_HOLE_CLEARANCE_MM: f64 = 0.2;

struct Candidate {
    printer_id: PrinterId,
    name: String,
    volume: Size,
    nozzle: Option<f64>,
}

/// The target for a build, as the worker takes it and as the version shows
/// it; `None` when no printer's build volume is known.
pub async fn resolve(
    app: &AppState,
    answers: &Map<String, Value>,
) -> Result<Option<(Target, Value)>, ServiceError> {
    let mut tx = app.db.read().await?;
    let printers = fleet::list_printers(&mut tx).await?;
    let mut candidates = Vec::new();
    for p in printers {
        let Ok(id) = PrinterId::parse(&p.printer_id) else {
            continue;
        };
        let doc = config::get(&mut tx, &SettingsTarget::Printer(id.clone())).await?;
        let Ok(view) = serde_json::from_value::<ResolvedPrinter>(doc.resolved) else {
            continue;
        };
        let profile = view.effective_profile();
        let Some(v) = profile.values.build_volume_mm.value else {
            continue;
        };
        if !(v.x > 0.0 && v.y > 0.0 && v.z > 0.0) {
            continue;
        }
        candidates.push(Candidate {
            printer_id: id,
            name: p.name,
            volume: Size {
                x: v.x,
                y: v.y,
                z: v.z,
            },
            nozzle: profile.values.nozzle_diameter_mm.value,
        });
    }
    tx.rollback().await?;

    let chosen = answers.get("printer_id").and_then(Value::as_str);
    let (pick, how) = match candidates
        .iter()
        .find(|c| Some(c.printer_id.as_str()) == chosen)
    {
        Some(c) => (Some(c), TargetChosen::Intake),
        None => {
            let key = |c: &Candidate| {
                (
                    c.volume.x * c.volume.y * c.volume.z,
                    c.volume.x * c.volume.y,
                )
            };
            let largest = candidates.iter().max_by(|a, b| {
                key(a)
                    .partial_cmp(&key(b))
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            (largest, TargetChosen::Largest)
        }
    };
    let Some(c) = pick else {
        return Ok(None);
    };
    let target = Target {
        printer_id: c.printer_id.clone(),
        build_volume_mm: c.volume,
        nozzle_diameter_mm: c.nozzle,
        hole_clearance_mm: DEFAULT_HOLE_CLEARANCE_MM,
        chosen: how,
    };
    let shown = json!({
        "printer_id": c.printer_id,
        "printer_name": c.name,
        "chosen": how,
        "build_volume_mm": {"x": c.volume.x, "y": c.volume.y, "z": c.volume.z},
        "nozzle_diameter_mm": c.nozzle,
        "hole_clearance_mm": DEFAULT_HOLE_CLEARANCE_MM,
    });
    Ok(Some((target, shown)))
}
