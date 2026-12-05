//! What the server reads from a G-code file for the policy and the
//! approval card: the highest nozzle and bed targets, the material, the
//! slicer's time estimate, the nozzle diameter and the extents of the
//! moves. A fact the file does not state is unknown, and the policy then
//! asks a person (safety policy, check 5). This is not the bridge's G-code
//! scan (gate rule 10), which checks the file again before every start.

use serde::{Deserialize, Serialize};

/// The facts of one G-code file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GcodeFacts {
    /// The material, from the slicer's comments.
    pub material: Option<String>,
    /// The highest nozzle target (`M104`/`M109`), °C.
    pub nozzle_c: u16,
    /// The highest bed target (`M140`/`M190`), °C.
    pub bed_c: u16,
    /// The slicer's time estimate, s.
    pub estimated_s: Option<u32>,
    /// The nozzle diameter it was sliced for, mm.
    pub nozzle_diameter_mm: Option<f64>,
    /// The largest X, Y and Z of absolute moves, mm (unknown after a
    /// relative move or a negative coordinate).
    pub extents_mm: Option<[f64; 3]>,
}

/// A number after `letter` in `words` (`S215`, `s 215`).
fn param(words: &str, letter: char) -> Option<f64> {
    let chars = words.char_indices();
    for (i, c) in chars {
        if c.eq_ignore_ascii_case(&letter) {
            let rest = words[i + c.len_utf8()..].trim_start();
            let end = rest
                .find(|ch: char| !(ch.is_ascii_digit() || ch == '.' || ch == '-' || ch == '+'))
                .unwrap_or(rest.len());
            if let Ok(v) = rest[..end].parse::<f64>() {
                return Some(v);
            }
        }
    }
    None
}

/// The code at the start of a command (`M104`, `G1`), upper case.
fn code(command: &str) -> Option<(char, u32, &str)> {
    let mut s = command.trim_start();
    if let Some(rest) = s.strip_prefix(['N', 'n']) {
        // A line number.
        let end = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        s = rest[end..].trim_start();
    }
    let letter = s.chars().next()?.to_ascii_uppercase();
    if letter != 'G' && letter != 'M' {
        return None;
    }
    let rest = s[1..].trim_start();
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    let n = rest[..end].parse().ok()?;
    Some((letter, n, &rest[end..]))
}

fn temp(v: f64) -> u16 {
    if v.is_finite() && v > 0.0 {
        v.ceil().min(f64::from(u16::MAX)) as u16
    } else {
        0
    }
}

/// `1h 2m 3s`, `2m 3s`, `1d 2h 3m 4s`.
fn duration_words(s: &str) -> Option<u32> {
    let mut total: u64 = 0;
    let mut any = false;
    for word in s.split_whitespace() {
        let (n, unit) = word.split_at(word.find(|c: char| !c.is_ascii_digit())?);
        let n: u64 = n.parse().ok()?;
        total += n * match unit {
            "d" => 86_400,
            "h" => 3600,
            "m" => 60,
            "s" => 1,
            _ => return None,
        };
        any = true;
    }
    any.then(|| total.min(u64::from(u32::MAX)) as u32)
}

fn comment_value(comment: &str, keys: &[&str]) -> Option<String> {
    let c = comment.trim();
    for key in keys {
        if c.len() > key.len() && c[..key.len()].eq_ignore_ascii_case(key) {
            let rest = c[key.len()..].trim_start();
            let rest = rest.strip_prefix(['=', ':']).unwrap_or(rest).trim();
            if !rest.is_empty() {
                return Some(rest.to_owned());
            }
        }
    }
    None
}

/// Read the facts of a G-code file.
pub fn read(bytes: &[u8]) -> GcodeFacts {
    let mut f = GcodeFacts::default();
    let mut max = [0f64; 3];
    let mut extents_known = true;
    let mut moved = false;
    for raw in bytes.split(|b| *b == b'\n') {
        let line = String::from_utf8_lossy(raw);
        let (command, comment) = match line.split_once(';') {
            Some((c, rest)) => (c, Some(rest)),
            None => (line.as_ref(), None),
        };
        if let Some(comment) = comment {
            if f.material.is_none()
                && let Some(v) = comment_value(comment, &["filament_type", "MATERIAL"])
            {
                let first = v.split(';').next().unwrap_or("").trim();
                if !first.is_empty() && first.len() <= 32 {
                    f.material = Some(first.to_owned());
                }
            }
            if f.estimated_s.is_none() {
                if let Some(v) = comment_value(comment, &["TIME"]) {
                    f.estimated_s = v.parse::<f64>().ok().map(|s| s.max(0.0) as u32);
                } else if let Some(v) = comment_value(
                    comment,
                    &[
                        "estimated printing time (normal mode)",
                        "total estimated time",
                    ],
                ) {
                    f.estimated_s = duration_words(&v);
                }
            }
            if f.nozzle_diameter_mm.is_none()
                && let Some(v) = comment_value(comment, &["nozzle_diameter"])
            {
                f.nozzle_diameter_mm = v
                    .split(',')
                    .next()
                    .and_then(|d| d.trim().parse::<f64>().ok())
                    .filter(|d| d.is_finite() && *d > 0.0);
            }
        }
        let Some((letter, n, words)) = code(command) else {
            continue;
        };
        match (letter, n) {
            ('M', 104 | 109) => {
                for p in ['S', 'R'] {
                    if let Some(v) = param(words, p) {
                        f.nozzle_c = f.nozzle_c.max(temp(v));
                    }
                }
            }
            ('M', 140 | 190) => {
                for p in ['S', 'R'] {
                    if let Some(v) = param(words, p) {
                        f.bed_c = f.bed_c.max(temp(v));
                    }
                }
            }
            ('G', 91) => extents_known = false,
            ('G', 0..=3) => {
                for (i, axis) in ['X', 'Y', 'Z'].into_iter().enumerate() {
                    if let Some(v) = param(words, axis) {
                        if !v.is_finite() || v < 0.0 {
                            extents_known = false;
                        } else {
                            max[i] = max[i].max(v);
                            moved = true;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    if extents_known && moved {
        f.extents_mm = Some(max);
    }
    f
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_prusa_style_comments_and_temperatures() {
        let g = b"; generated by PrusaSlicer\nM140 S60\nM104 S215 ; set\nM190 S60\nM109 S215\n\
G28\nG1 X10 Y20 Z0.2 F3000\nG1 X200.5 Y180\nG1 Z45\n\
; estimated printing time (normal mode) = 1h 2m 3s\n; filament_type = PETG\n; nozzle_diameter = 0.4\n";
        let f = read(g);
        assert_eq!(f.nozzle_c, 215);
        assert_eq!(f.bed_c, 60);
        assert_eq!(f.material.as_deref(), Some("PETG"));
        assert_eq!(f.estimated_s, Some(3723));
        assert_eq!(f.nozzle_diameter_mm, Some(0.4));
        assert_eq!(f.extents_mm, Some([200.5, 180.0, 45.0]));
    }

    #[test]
    fn reads_cura_style_and_unknowns() {
        let f =
            read(b";FLAVOR:Marlin\n;TIME:600\n;MATERIAL:PLA\nM104 S200\nM140 S55\nG91\nG1 X5\n");
        assert_eq!(f.estimated_s, Some(600));
        assert_eq!(f.material.as_deref(), Some("PLA"));
        assert_eq!(f.extents_mm, None, "relative moves: extents unknown");
        assert_eq!(f.nozzle_diameter_mm, None);
        let empty = read(b"");
        assert_eq!(empty, GcodeFacts::default());
    }

    #[test]
    fn line_numbers_and_spaces() {
        let f = read(b"N10 m 104 s 230*12\nN11 M140 R70\n");
        assert_eq!(f.nozzle_c, 230);
        assert_eq!(f.bed_c, 70);
    }
}
