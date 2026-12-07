//! Printer queries (`printer.query`; spec `printer-driver-interface.md`,
//! "Queries"): the one read-only Moonraker request each named question
//! sends, and how its answer is read into fields. Nothing here posts, runs
//! G-code or changes the printer.

use refab_driver::{PrinterQuery, QueryAnswer};
use serde_json::{Map, Value, json};

use crate::api::f32_at;
use crate::caps::KlipperConfig;

/// Firmware: Klipper's version and state.
pub const QUERY_INFO: &str = "GET /printer/info";
/// Position: the G-code position and the homed axes.
pub const QUERY_POSITION: &str = "GET /printer/objects/query?gcode_move&toolhead";
/// Endstops: Klipper's `QUERY_ENDSTOPS`, through Moonraker's read-only route.
pub const QUERY_ENDSTOPS: &str = "GET /printer/query_endstops/status";
/// Temperatures: the first nozzle and the bed.
pub const QUERY_TEMPERATURES: &str = "GET /printer/objects/query?extruder&heater_bed";
/// Settings: the configuration (also read by `connect` and detection).
pub const QUERY_SETTINGS: &str = crate::driver::QUERY_CONFIG;
/// Bed mesh (also read by detection).
pub const QUERY_MESH: &str = crate::driver::QUERY_BED_MESH;

/// Every request a query may send, exactly as passed to the gate's `allow`.
pub const QUERY_REQUESTS: &[&str] = &[
    QUERY_INFO,
    QUERY_POSITION,
    QUERY_ENDSTOPS,
    QUERY_TEMPERATURES,
    QUERY_SETTINGS,
    QUERY_MESH,
];

/// The request `query` sends.
pub fn request(query: PrinterQuery) -> &'static str {
    match query {
        PrinterQuery::FirmwareInfo => QUERY_INFO,
        PrinterQuery::Position => QUERY_POSITION,
        PrinterQuery::Endstops => QUERY_ENDSTOPS,
        PrinterQuery::Temperatures => QUERY_TEMPERATURES,
        PrinterQuery::Settings => QUERY_SETTINGS,
        PrinterQuery::BedMesh => QUERY_MESH,
    }
}

fn num(v: f64) -> Value {
    if v.is_finite() { json!(v) } else { Value::Null }
}

fn f32_num(v: f32) -> Value {
    v.to_string().parse::<f64>().map_or(Value::Null, num)
}

/// The answer to `query` from Moonraker's `result`.
pub fn answer(query: PrinterQuery, result: &Value) -> QueryAnswer {
    let status = |name: &str| result.pointer(&format!("/status/{name}"));
    let (data, shown) = match query {
        PrinterQuery::FirmwareInfo => (firmware_info(result), result.clone()),
        PrinterQuery::Position => (
            position(status("gcode_move"), status("toolhead")),
            result.get("status").cloned().unwrap_or_default(),
        ),
        PrinterQuery::Endstops => (endstops(result), result.clone()),
        PrinterQuery::Temperatures => (
            temperatures(status("extruder"), status("heater_bed")),
            result.get("status").cloned().unwrap_or_default(),
        ),
        PrinterQuery::Settings => settings(result),
        PrinterQuery::BedMesh => (
            bed_mesh(status("bed_mesh")),
            status("bed_mesh").cloned().unwrap_or_default(),
        ),
    };
    let text = serde_json::to_string_pretty(&shown).unwrap_or_default();
    QueryAnswer::new(data, text.lines().map(str::to_owned))
}

fn firmware_info(info: &Value) -> Map<String, Value> {
    let mut data = Map::new();
    data.insert("firmware_name".into(), json!("Klipper"));
    if let Some(v) = info
        .get("software_version")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
    {
        data.insert("firmware_version".into(), json!(v));
    }
    data
}

fn position(gcode_move: Option<&Value>, toolhead: Option<&Value>) -> Map<String, Value> {
    let mut data = Map::new();
    // The G-code position is what `M114` reports; the toolhead's is the
    // fallback.
    let pos = gcode_move
        .and_then(|g| g.get("gcode_position"))
        .or_else(|| toolhead.and_then(|t| t.get("position")))
        .and_then(Value::as_array);
    if let Some(pos) = pos {
        let values: Vec<Option<f64>> = pos.iter().map(Value::as_f64).collect();
        if let [Some(x), Some(y), Some(z), rest @ ..] = values.as_slice() {
            data.insert("x_mm".into(), num(*x));
            data.insert("y_mm".into(), num(*y));
            data.insert("z_mm".into(), num(*z));
            if let Some(Some(e)) = rest.first() {
                data.insert("e_mm".into(), num(*e));
            }
        }
    }
    if let Some(h) = toolhead
        .and_then(|t| t.get("homed_axes"))
        .and_then(Value::as_str)
    {
        data.insert("homed_axes".into(), json!(h));
    }
    data
}

fn endstops(result: &Value) -> Map<String, Value> {
    let mut switches = Map::new();
    if let Some(map) = result.as_object() {
        for (name, state) in map {
            let Some(state) = state.as_str().map(str::to_ascii_lowercase) else {
                continue;
            };
            if state == "open" || state == "triggered" {
                switches.insert(name.to_ascii_lowercase(), json!(state));
            }
        }
    }
    let mut data = Map::new();
    if !switches.is_empty() {
        data.insert("endstops".into(), Value::Object(switches));
    }
    data
}

fn temperatures(extruder: Option<&Value>, bed: Option<&Value>) -> Map<String, Value> {
    let mut temps = Vec::new();
    for (heater, v) in [("nozzle", extruder), ("bed", bed)] {
        let Some(actual) = v.and_then(|v| v.get("temperature")).and_then(Value::as_f64) else {
            continue;
        };
        let mut t = Map::new();
        t.insert("heater".into(), json!(heater));
        t.insert("actual_c".into(), num(actual));
        if let Some(target) = v.and_then(|v| v.get("target")).and_then(Value::as_f64) {
            t.insert("target_c".into(), num(target));
        }
        temps.push(Value::Object(t));
    }
    let mut data = Map::new();
    if !temps.is_empty() {
        data.insert("temps".into(), Value::Array(temps));
    }
    data
}

fn pid(section: Option<&Value>) -> Option<Value> {
    let s = section?;
    Some(json!({
        "p": f32_num(f32_at(s, "pid_kp")?),
        "i": f32_num(f32_at(s, "pid_ki")?),
        "d": f32_num(f32_at(s, "pid_kd")?),
    }))
}

/// The fields of the configuration, and the sections they came from (the
/// whole configuration is too long to send back as lines).
fn settings(result: &Value) -> (Map<String, Value>, Value) {
    let mut data = Map::new();
    let settings = result
        .pointer("/status/configfile/settings")
        .cloned()
        .unwrap_or_default();
    let Some(cfg) = KlipperConfig::from_query(result) else {
        return (data, Value::Null);
    };
    let axes = |l: refab_driver::AxisLimits| {
        let mut m = Map::new();
        m.insert("x".into(), f32_num(l.x));
        m.insert("y".into(), f32_num(l.y));
        m.insert("z".into(), f32_num(l.z));
        if let Some(e) = l.e {
            m.insert("e".into(), f32_num(e));
        }
        Value::Object(m)
    };
    if let Some(l) = cfg.max_feedrate {
        data.insert("max_feedrate_mm_s".into(), axes(l));
    }
    if let Some(l) = cfg.max_accel {
        data.insert("max_accel_mm_s2".into(), axes(l));
    }
    if let Some(p) = cfg.probe {
        let mut m = Map::new();
        if let Some(x) = p.x_mm {
            m.insert("x".into(), f32_num(x));
        }
        if let Some(y) = p.y_mm {
            m.insert("y".into(), f32_num(y));
        }
        m.insert("z".into(), f32_num(p.z_mm));
        data.insert("probe_offset_mm".into(), Value::Object(m));
    }
    if let Some(p) = pid(settings.get("extruder")) {
        data.insert("hotend_pid".into(), p);
    }
    if let Some(p) = pid(settings.get("heater_bed")) {
        data.insert("bed_pid".into(), p);
    }
    let mut shown = Map::new();
    for section in [
        "printer",
        "extruder",
        "heater_bed",
        "probe",
        "bltouch",
        "bed_mesh",
    ] {
        if let Some(v) = settings.get(section) {
            shown.insert(section.into(), v.clone());
        }
    }
    (data, Value::Object(shown))
}

fn bed_mesh(mesh: Option<&Value>) -> Map<String, Value> {
    let mut data = Map::new();
    let Some(mesh) = mesh else { return data };
    let profile = mesh
        .get("profile_name")
        .and_then(Value::as_str)
        .unwrap_or("");
    data.insert("leveling_on".into(), Value::Bool(!profile.is_empty()));
    if !profile.is_empty() {
        data.insert("profile".into(), json!(profile));
    }
    let rows: Option<Vec<Value>> =
        mesh.get("probed_matrix")
            .and_then(Value::as_array)
            .map(|rows| {
                rows.iter()
                    .filter_map(Value::as_array)
                    .map(|r| Value::Array(r.iter().filter_map(Value::as_f64).map(num).collect()))
                    .collect()
            });
    if let Some(rows) = rows.filter(|r| {
        r.iter()
            .any(|row| row.as_array().is_some_and(|a| !a.is_empty()))
    }) {
        data.insert("mesh".into(), Value::Array(rows));
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_query_has_one_listed_request_and_each_only_reads() {
        for q in PrinterQuery::ALL {
            assert!(QUERY_REQUESTS.contains(&request(q)), "{q}");
        }
        for r in QUERY_REQUESTS {
            assert!(r.starts_with("GET /printer/"), "{r}");
            assert!(!r.contains("gcode/script"), "{r}");
        }
    }

    #[test]
    fn endstops_are_lower_case() {
        let a = answer(
            PrinterQuery::Endstops,
            &json!({"x": "open", "y": "TRIGGERED", "z": "open"}),
        );
        assert_eq!(
            a.data["endstops"],
            json!({"x": "open", "y": "triggered", "z": "open"})
        );
        assert!(!a.lines.is_empty());
    }

    #[test]
    fn position_prefers_the_gcode_position() {
        let a = answer(
            PrinterQuery::Position,
            &json!({"status": {
                "gcode_move": {"gcode_position": [10.0, 20.0, 0.3, 1.5]},
                "toolhead": {"position": [11.0, 21.0, 0.3, 1.5], "homed_axes": "xyz"}
            }}),
        );
        assert_eq!(
            Value::Object(a.data),
            json!({"x_mm": 10.0, "y_mm": 20.0, "z_mm": 0.3, "e_mm": 1.5, "homed_axes": "xyz"})
        );
    }

    #[test]
    fn bed_mesh_reads_the_probed_matrix() {
        let fixture: Value = serde_json::from_str(crate::fixtures::BED_MESH_VORON).unwrap();
        let a = answer(PrinterQuery::BedMesh, &fixture["result"]);
        assert_eq!(a.data["leveling_on"], true);
        assert_eq!(a.data["profile"], "default");
        assert_eq!(a.data["mesh"][2][0], -0.021);
    }

    #[test]
    fn settings_read_the_configuration() {
        let fixture: Value = serde_json::from_str(crate::fixtures::CONFIGFILE_VORON).unwrap();
        let a = answer(PrinterQuery::Settings, &fixture["result"]);
        assert!(a.data["max_feedrate_mm_s"]["x"].is_number(), "{:?}", a.data);
        assert!(a.data["max_accel_mm_s2"]["x"].is_number(), "{:?}", a.data);
        // Klipper has no steps per mm (it has rotation distances): left out.
        assert!(a.data.get("steps_per_mm").is_none());
        assert!(a.lines.len() > 1);
    }
}
