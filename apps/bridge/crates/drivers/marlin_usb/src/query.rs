//! Printer queries (`printer.query`; spec `printer-driver-interface.md`,
//! "Queries"): the one line each named question sends, and how its answer
//! is read into fields.
//!
//! Every parser is lenient, like detection's: a line it does not understand
//! is skipped and a value it cannot read is left out, never guessed. The
//! printer's own lines always travel with the answer.

use refab_driver::serde_json::{Map, Value, json};
use refab_driver::{Heater, PrinterQuery, QueryAnswer};

use crate::caps::M115Report;
use crate::detect::M420Report;
use crate::temps::parse_report;

/// The only lines a query sends, exactly as sent. The bridge's gate allows
/// the same list (`refab_gate::PRINTER_QUERY_LINES`); the connection task
/// refuses anything else too (defence in depth).
pub const QUERY_LINES: &[&str] = &["M115", "M114", "M119", "M105", "M503", "M420 V"];

/// The line `query` sends.
pub fn line(query: PrinterQuery) -> &'static str {
    match query {
        PrinterQuery::FirmwareInfo => "M115",
        PrinterQuery::Position => "M114",
        PrinterQuery::Endstops => "M119",
        PrinterQuery::Temperatures => "M105",
        PrinterQuery::Settings => "M503",
        PrinterQuery::BedMesh => "M420 V",
    }
}

/// The answer to `query` from the printer's `lines` (everything it said
/// before its `ok`, and the `ok` itself when it carried the answer).
pub fn answer(query: PrinterQuery, lines: Vec<String>) -> QueryAnswer {
    let text: Vec<&str> = lines.iter().map(String::as_str).collect();
    let data = match query {
        PrinterQuery::FirmwareInfo => firmware_info(&text),
        PrinterQuery::Position => position(&text),
        PrinterQuery::Endstops => endstops(&text),
        PrinterQuery::Temperatures => temperatures(&text),
        PrinterQuery::Settings => settings(&text),
        PrinterQuery::BedMesh => bed_mesh(&text),
    };
    QueryAnswer::new(data, lines)
}

/// `echo:` prefix removed, trimmed.
fn body(line: &str) -> &str {
    let line = line.trim();
    line.strip_prefix("echo:").unwrap_or(line).trim()
}

fn num(v: f32) -> Value {
    // f32 → f64 through its shortest text, so 0.1 stays 0.1, not 0.10000000149.
    v.to_string()
        .parse::<f64>()
        .map_or(Value::Null, Value::from)
}

fn firmware_info(lines: &[&str]) -> Map<String, Value> {
    let mut data = Map::new();
    let Some(r) = M115Report::parse(lines.iter().copied()) else {
        return data;
    };
    data.insert("firmware_name".into(), json!(r.firmware_name));
    if !r.firmware_version.is_empty() {
        data.insert("firmware_version".into(), json!(r.firmware_version));
    }
    if let Some(m) = r.machine_type.filter(|m| !m.is_empty()) {
        data.insert("machine_type".into(), json!(m));
    }
    if let Some(p) = r.protocol_version.filter(|p| !p.is_empty()) {
        data.insert("protocol_version".into(), json!(p));
    }
    if let Some(n) = r.extruder_count {
        data.insert("extruder_count".into(), json!(n));
    }
    if !r.caps.is_empty() {
        let caps: Map<String, Value> = r
            .caps
            .into_iter()
            .map(|(k, v)| (k, Value::Bool(v)))
            .collect();
        data.insert("capabilities".into(), Value::Object(caps));
    }
    data
}

/// `X:0.00 Y:0.00 Z:0.00 E:0.00 Count X:0 Y:0 Z:0`: the part before
/// `Count` (the stepper counts are not millimetres).
fn position(lines: &[&str]) -> Map<String, Value> {
    let mut data = Map::new();
    for line in lines {
        let text = body(line);
        let logical = text.split("Count").next().unwrap_or("");
        let mut found = Map::new();
        for token in logical.split_whitespace() {
            let Some((axis, value)) = token.split_once(':') else {
                continue;
            };
            let key = match axis {
                "X" => "x_mm",
                "Y" => "y_mm",
                "Z" => "z_mm",
                "E" => "e_mm",
                _ => continue,
            };
            if let Ok(v) = value.parse::<f32>()
                && v.is_finite()
            {
                found.insert(key.into(), num(v));
            }
        }
        if ["x_mm", "y_mm", "z_mm"]
            .iter()
            .all(|k| found.contains_key(*k))
        {
            data = found;
        }
    }
    data
}

/// `x_min: open`, `z_probe: TRIGGERED`, `filament: open` …
fn endstops(lines: &[&str]) -> Map<String, Value> {
    let mut switches = Map::new();
    for line in lines {
        let text = body(line);
        let Some((name, state)) = text.split_once(':') else {
            continue;
        };
        let name = name.trim();
        let state = state.trim().to_ascii_lowercase();
        let valid_name =
            !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        if valid_name && (state == "open" || state == "triggered") {
            switches.insert(name.to_ascii_lowercase(), json!(state));
        }
    }
    let mut data = Map::new();
    if !switches.is_empty() {
        data.insert("endstops".into(), Value::Object(switches));
    }
    data
}

fn heater_json(heater: Heater) -> (&'static str, Option<u8>) {
    match heater {
        Heater::Nozzle(i) => ("nozzle", Some(i)),
        Heater::Bed => ("bed", None),
        Heater::Chamber => ("chamber", None),
    }
}

/// `ok T:20.1 /0.0 B:20.3 /0.0 @:0 B@:0` (or the same without `ok`).
fn temperatures(lines: &[&str]) -> Map<String, Value> {
    let mut data = Map::new();
    let Some(readings) = lines.iter().rev().find_map(|l| parse_report(l)) else {
        return data;
    };
    let temps: Vec<Value> = readings
        .into_iter()
        .map(|r| {
            let (heater, index) = heater_json(r.heater);
            let mut t = Map::new();
            t.insert("heater".into(), json!(heater));
            if let Some(i) = index.filter(|i| *i != 0) {
                t.insert("index".into(), json!(i));
            }
            t.insert("actual_c".into(), num(r.actual_c));
            if let Some(target) = r.target_c {
                t.insert("target_c".into(), num(target));
            }
            Value::Object(t)
        })
        .collect();
    if !temps.is_empty() {
        data.insert("temps".into(), Value::Array(temps));
    }
    data
}

/// The command word and its lettered values: `M92 X80.00 Y80.00` →
/// (`M92`, [('X', 80.0), ('Y', 80.0)]). Comments (`; …`) are dropped.
fn setting(line: &str) -> Option<(&str, Vec<(char, f32)>)> {
    let text = body(line).split(';').next().unwrap_or("").trim();
    let mut words = text.split_whitespace();
    let word = words.next()?;
    let mut chars = word.chars();
    let letter = chars.next()?;
    let digits = chars.as_str();
    if !(matches!(letter, 'G' | 'M')
        && !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let params = words
        .filter_map(|w| {
            let mut c = w.chars();
            let l = c.next()?;
            let v = c.as_str().parse::<f32>().ok().filter(|v| v.is_finite())?;
            Some((l, v))
        })
        .collect();
    Some((word, params))
}

fn get(params: &[(char, f32)], letter: char) -> Option<f32> {
    params.iter().find(|(l, _)| *l == letter).map(|(_, v)| *v)
}

/// `{x, y, z, e?}`, when X, Y and Z are all there.
fn axes(params: &[(char, f32)]) -> Option<Value> {
    let mut m = Map::new();
    for (letter, key) in [('X', "x"), ('Y', "y"), ('Z', "z")] {
        m.insert(key.into(), num(get(params, letter)?));
    }
    if let Some(e) = get(params, 'E') {
        m.insert("e".into(), num(e));
    }
    Some(Value::Object(m))
}

fn pid(params: &[(char, f32)]) -> Option<Value> {
    Some(json!({
        "p": num(get(params, 'P')?),
        "i": num(get(params, 'I')?),
        "d": num(get(params, 'D')?),
    }))
}

fn settings(lines: &[&str]) -> Map<String, Value> {
    let mut data = Map::new();
    let mut put = |key: &str, v: Option<Value>| {
        // The first line for a group wins (per-extruder lines come after).
        if let Some(v) = v
            && !data.contains_key(key)
        {
            data.insert(key.into(), v);
        }
    };
    for line in lines {
        let Some((word, p)) = setting(line) else {
            continue;
        };
        match word {
            "M92" => put("steps_per_mm", axes(&p)),
            "M203" => put("max_feedrate_mm_s", axes(&p)),
            "M201" => put("max_accel_mm_s2", axes(&p)),
            "M204" => {
                let mut a = Map::new();
                // Marlin 1.1 and 2 write the print acceleration as P (S on
                // older builds).
                if let Some(v) = get(&p, 'P').or_else(|| get(&p, 'S')) {
                    a.insert("print".into(), num(v));
                }
                if let Some(v) = get(&p, 'R') {
                    a.insert("retract".into(), num(v));
                }
                if let Some(v) = get(&p, 'T') {
                    a.insert("travel".into(), num(v));
                }
                put(
                    "acceleration_mm_s2",
                    (!a.is_empty()).then_some(Value::Object(a)),
                );
            }
            "M206" => put("home_offset_mm", axes(&p)),
            "M851" => {
                let probe = get(&p, 'Z').map(|z| {
                    let mut m = Map::new();
                    if let Some(x) = get(&p, 'X') {
                        m.insert("x".into(), num(x));
                    }
                    if let Some(y) = get(&p, 'Y') {
                        m.insert("y".into(), num(y));
                    }
                    m.insert("z".into(), num(z));
                    Value::Object(m)
                });
                put("probe_offset_mm", probe);
            }
            "M301" => put("hotend_pid", pid(&p)),
            "M304" => put("bed_pid", pid(&p)),
            "M420" => {
                put("leveling_on", get(&p, 'S').map(|s| Value::Bool(s != 0.0)));
                put("fade_height_mm", get(&p, 'Z').map(num));
            }
            _ => {}
        }
    }
    data
}

/// `M420 V`: the levelling state, the fade height and the mesh, as rows of
/// Z offsets in the order printed. A row is a line that starts with its row
/// number followed by numbers (`[…]` marks and `+` signs are read).
fn bed_mesh(lines: &[&str]) -> Map<String, Value> {
    let mut data = Map::new();
    let state = M420Report::parse(lines.iter().copied());
    if let Some(on) = state.leveling_on {
        data.insert("leveling_on".into(), Value::Bool(on));
    }
    let mut rows: Vec<Value> = Vec::new();
    let mut in_mesh = false;
    for line in lines {
        let text = body(line);
        let lower = text.to_ascii_lowercase();
        if lower.starts_with("bilinear leveling grid")
            || lower.starts_with("mesh bed level data")
            || lower.starts_with("bed topography report")
        {
            in_mesh = true;
            continue;
        }
        if let Some(fade) = lower.strip_prefix("fade height")
            && let Ok(v) = fade.trim().parse::<f32>()
            && v.is_finite()
        {
            data.insert("fade_height_mm".into(), num(v));
            continue;
        }
        if !in_mesh {
            continue;
        }
        // The column numbers above the grid (`0 1 2`) are not a row.
        if text.split_whitespace().all(|w| w.parse::<u32>().is_ok()) {
            continue;
        }
        let mut words = text.split_whitespace();
        let Some(first) = words.next() else { continue };
        if first.parse::<u32>().is_err() {
            continue;
        }
        let values: Option<Vec<Value>> = words
            .map(|w| {
                w.trim_matches(|c| c == '[' || c == ']')
                    .parse::<f32>()
                    .ok()
                    .filter(|v| v.is_finite())
                    .map(num)
            })
            .collect();
        if let Some(values) = values.filter(|v| !v.is_empty()) {
            rows.push(Value::Array(values));
        }
    }
    if !rows.is_empty() {
        data.insert("mesh".into(), Value::Array(rows));
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures;

    fn lines(text: &str) -> Vec<String> {
        text.lines()
            .filter(|l| l.trim() != "ok" && !l.trim().is_empty())
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn every_query_has_one_listed_line() {
        for q in PrinterQuery::ALL {
            assert!(QUERY_LINES.contains(&line(q)), "{q}");
        }
        assert_eq!(QUERY_LINES.len(), PrinterQuery::ALL.len());
    }

    #[test]
    fn firmware_info_reads_m115() {
        let a = answer(
            PrinterQuery::FirmwareInfo,
            lines(fixtures::M115_ENDER3_MARLIN_1_1),
        );
        assert_eq!(a.data["firmware_name"], "Marlin");
        assert_eq!(a.data["firmware_version"], "1.1.6");
        assert_eq!(a.data["machine_type"], "Ender-3");
        assert_eq!(a.data["extruder_count"], 1);
        assert_eq!(a.data["capabilities"]["AUTOREPORT_TEMP"], true);
        assert_eq!(a.data["capabilities"]["EMERGENCY_PARSER"], false);
        assert_eq!(a.lines.len(), 15);
        assert!(!a.truncated);
    }

    #[test]
    fn position_reads_m114_without_the_step_counts() {
        let a = answer(
            PrinterQuery::Position,
            vec!["X:10.50 Y:-2.00 Z:0.20 E:0.00 Count X:840 Y:-160 Z:80".into()],
        );
        assert_eq!(
            Value::Object(a.data),
            json!({"x_mm": 10.5, "y_mm": -2.0, "z_mm": 0.2, "e_mm": 0.0})
        );
    }

    #[test]
    fn endstops_read_m119() {
        let a = answer(
            PrinterQuery::Endstops,
            vec![
                "Reporting endstop status".into(),
                "x_min: open".into(),
                "y_min: open".into(),
                "z_min: TRIGGERED".into(),
                "filament: open".into(),
            ],
        );
        assert_eq!(
            a.data["endstops"],
            json!({"x_min": "open", "y_min": "open", "z_min": "triggered", "filament": "open"})
        );
    }

    #[test]
    fn temperatures_read_the_ok_line() {
        let a = answer(
            PrinterQuery::Temperatures,
            vec!["ok T:20.1 /0.0 B:20.3 /60.0 @:0 B@:0".into()],
        );
        assert_eq!(
            a.data["temps"],
            json!([
                {"heater": "nozzle", "actual_c": 20.1, "target_c": 0.0},
                {"heater": "bed", "actual_c": 20.3, "target_c": 60.0}
            ])
        );
    }

    #[test]
    fn settings_read_m503_of_marlin_1_1() {
        let a = answer(
            PrinterQuery::Settings,
            lines(fixtures::M503_ENDER3_MARLIN_1_1),
        );
        let d = Value::Object(a.data);
        assert_eq!(
            d["steps_per_mm"],
            json!({"x": 80.0, "y": 80.0, "z": 400.0, "e": 93.0})
        );
        assert_eq!(
            d["max_feedrate_mm_s"],
            json!({"x": 500.0, "y": 500.0, "z": 5.0, "e": 25.0})
        );
        assert_eq!(
            d["max_accel_mm_s2"],
            json!({"x": 500.0, "y": 500.0, "z": 100.0, "e": 5000.0})
        );
        assert_eq!(
            d["acceleration_mm_s2"],
            json!({"print": 500.0, "retract": 500.0, "travel": 1000.0})
        );
        assert_eq!(d["home_offset_mm"], json!({"x": 0.0, "y": 0.0, "z": 0.0}));
        assert_eq!(d["hotend_pid"], json!({"p": 21.73, "i": 1.54, "d": 76.55}));
        // Not reported by this printer: left out, not guessed.
        for absent in [
            "probe_offset_mm",
            "bed_pid",
            "leveling_on",
            "fade_height_mm",
        ] {
            assert!(d.get(absent).is_none(), "{absent}");
        }
    }

    #[test]
    fn settings_read_the_probe_and_levelling_of_a_bltouch_build() {
        let a = answer(PrinterQuery::Settings, lines(fixtures::M503_ENDER3_BLTOUCH));
        let d = Value::Object(a.data);
        assert_eq!(
            d["probe_offset_mm"],
            json!({"x": -44.0, "y": -6.0, "z": -2.05})
        );
        assert_eq!(d["bed_pid"], json!({"p": 462.1, "i": 85.47, "d": 624.59}));
        assert_eq!(d["leveling_on"], true);
        assert_eq!(d["fade_height_mm"], 10.0);
    }

    #[test]
    fn bed_mesh_reads_the_bilinear_grid() {
        let a = answer(PrinterQuery::BedMesh, lines(fixtures::M420V_ENDER3_BLTOUCH));
        let d = Value::Object(a.data);
        assert_eq!(d["leveling_on"], true);
        assert_eq!(d["fade_height_mm"], 10.0);
        assert_eq!(
            d["mesh"],
            json!([
                [0.123, 0.09, 0.015],
                [0.061, 0.0, -0.042],
                [-0.01, -0.072, -0.11]
            ])
        );
    }

    #[test]
    fn an_unreadable_answer_keeps_its_lines_and_no_fields() {
        let a = answer(
            PrinterQuery::BedMesh,
            vec!["echo:Unknown command: \"M420 V\"".into()],
        );
        assert!(a.data.is_empty());
        assert_eq!(a.lines, ["echo:Unknown command: \"M420 V\""]);
    }

    #[test]
    fn a_long_answer_is_cut_and_says_so() {
        let many: Vec<String> = (0..500).map(|i| format!("echo:line {i}")).collect();
        let a = answer(PrinterQuery::Settings, many);
        assert_eq!(a.lines.len(), refab_driver::MAX_QUERY_LINES);
        assert!(a.truncated);
        let wide = answer(PrinterQuery::Settings, vec!["x".repeat(300)]);
        assert_eq!(wide.lines[0].len(), refab_driver::MAX_QUERY_LINE_CHARS);
        assert!(wide.truncated);
    }
}
