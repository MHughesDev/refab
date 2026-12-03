//! What the slicer's own comments in the G-code say about the print, for
//! `get_slice`: filament used (grams and millimetres) and the layer height.
//! The time, the temperatures and the material come from the job's G-code
//! facts (`jobs::gcode`), which the policy reads too. Pure: no I/O.

/// The slicer's figures, where its comments state them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    /// Filament, g.
    pub filament_g: Option<f64>,
    /// Filament, mm.
    pub filament_mm: Option<f64>,
    /// Layer height, mm.
    pub layer_height_mm: Option<f64>,
}

/// The value after `key =` in a comment, if the comment is that key.
fn value<'a>(comment: &'a str, key: &str) -> Option<&'a str> {
    let c = comment.trim();
    let rest = c.strip_prefix(key)?.trim_start();
    rest.strip_prefix('=').map(str::trim)
}

/// A sum of comma-separated numbers (one per extruder).
fn sum(v: &str) -> Option<f64> {
    let mut total = 0.0;
    for part in v.split(',') {
        let n: f64 = part.trim().parse().ok()?;
        if !n.is_finite() || n < 0.0 {
            return None;
        }
        total += n;
    }
    Some(total)
}

/// Read the figures of a G-code file. PrusaSlicer and OrcaSlicer both write
/// `; filament used [g] = …`, `; filament used [mm] = …` and, in the
/// settings block at the end, `; layer_height = …`; OrcaSlicer also writes
/// `; total filament used [g] = …`.
pub fn read(bytes: &[u8]) -> Report {
    let mut r = Report::default();
    for raw in bytes.split(|b| *b == b'\n') {
        let Some(at) = raw.iter().position(|b| *b == b';') else {
            continue;
        };
        let comment = String::from_utf8_lossy(&raw[at + 1..]);
        if r.filament_g.is_none()
            && let Some(v) = value(&comment, "filament used [g]")
                .or_else(|| value(&comment, "total filament used [g]"))
        {
            r.filament_g = sum(v);
        }
        if r.filament_mm.is_none()
            && let Some(v) = value(&comment, "filament used [mm]")
        {
            r.filament_mm = sum(v);
        }
        if r.layer_height_mm.is_none()
            && let Some(v) = value(&comment, "layer_height")
        {
            r.layer_height_mm = v.parse().ok().filter(|h: &f64| h.is_finite() && *h > 0.0);
        }
    }
    r
}
