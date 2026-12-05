//! Klipper's extended commands and macros (ADR-0050; safety policy, gate
//! rule 10), each case in a job file (`job.start`'s scan, `gcode_scan`) and
//! on a raw `printer.gcode` line (`over_cap` for a temperature, `not_allowed`
//! for anything else). Caps: 250 °C nozzle, 100 °C bed, no chamber.

use super::*;
use crate::verdict::Verdict;

/// A world with raw G-code on, so a raw line reaches the scan rules.
fn world() -> World {
    let mut w = World::new();
    w.set_printer(|p| p.safety.raw_gcode_allowed = true);
    w
}

/// `line` inside an otherwise ordinary job file, started with a human token.
fn in_file(w: &mut World, line: &str) -> Verdict {
    let mut gate = World::gate();
    w.set_file(&format!(
        "; sliced\nM140 S60\nM104 S200\nG28\n{line}\nG1 X10 Y10 E1\n"
    ));
    let start = w.start();
    w.check(&mut gate, &start)
}

/// `line` as a raw `printer.gcode` line.
fn raw_line(w: &mut World, line: &str) -> Verdict {
    let mut gate = World::gate();
    let raw = w.raw(line);
    w.check(&mut gate, &raw)
}

#[track_caller]
fn passes(w: &mut World, line: &str) {
    let v = in_file(w, line);
    assert!(v.is_accepted(), "file, {line:?}: {v}");
    let v = raw_line(w, line);
    assert!(v.is_accepted(), "raw, {line:?}: {v}");
}

/// Refused in a file (`gcode_scan`) and on a raw line (`over_cap` for a
/// temperature, else `not_allowed`).
#[track_caller]
fn refused(w: &mut World, line: &str, temperature: bool) {
    let v = in_file(w, line);
    assert_rejected(&v, Rule::GcodeScan, RejectReason::GcodeScan);
    let v = raw_line(w, line);
    if temperature {
        assert_rejected(&v, Rule::TempCaps, RejectReason::OverCap);
    } else {
        assert_rejected(&v, Rule::GcodeScan, RejectReason::NotAllowed);
    }
}

#[test]
fn klipper_set_heater_temperature_checked_against_caps() {
    let mut w = world();
    for ok in [
        "SET_HEATER_TEMPERATURE HEATER=extruder TARGET=250",
        "SET_HEATER_TEMPERATURE HEATER=extruder1 TARGET=200",
        "SET_HEATER_TEMPERATURE HEATER=heater_bed TARGET=100",
        "set_heater_temperature heater=extruder target=215 ; lower case",
        "N12 SET_HEATER_TEMPERATURE HEATER=extruder TARGET=0",
        "SET_HEATER_TEMPERATURE HEATER=\"extruder\" TARGET='240.5'",
        "TEMPERATURE_WAIT SENSOR=extruder MINIMUM=200 MAXIMUM=250",
        "TEMPERATURE_WAIT SENSOR=heater_bed MINIMUM=55",
        "SET_HEATER_TEMPERATURE HEATER=extruder TARGET=200 # TARGET=999 after a comment",
    ] {
        passes(&mut w, ok);
    }
    for over in [
        "SET_HEATER_TEMPERATURE HEATER=extruder TARGET=999",
        "SET_HEATER_TEMPERATURE HEATER=extruder TARGET=251",
        "SET_HEATER_TEMPERATURE HEATER=heater_bed TARGET=101",
        "SET_HEATER_TEMPERATURE HEATER=EXTRUDER2 TARGET=300",
        "SET_HEATER_TEMPERATURE HEATER=extruder TARGET=200 TARGET=300",
        "SET_HEATER_TEMPERATURE HEATER=heater_bed HEATER=extruder TARGET=200",
        "N10SET_HEATER_TEMPERATURE HEATER=extruder TARGET=999",
        "\u{a0}SET_HEATER_TEMPERATURE HEATER=extruder TARGET=999",
        "SET_HEATER_TEMPERATURE\u{b}HEATER=extruder TARGET=999",
        "TEMPERATURE_WAIT SENSOR=extruder MINIMUM=300",
        "TEMPERATURE_WAIT SENSOR=heater_bed MAXIMUM=120",
        // Missing or unreadable targets.
        "SET_HEATER_TEMPERATURE HEATER=extruder",
        "SET_HEATER_TEMPERATURE HEATER=extruder TARGET=2e2",
        "SET_HEATER_TEMPERATURE HEATER=extruder TARGET=inf",
        "SET_HEATER_TEMPERATURE HEATER=extruder TARGET={params.T}",
        "SET_HEATER_TEMPERATURE HEATER=extruder TARGET=",
        "TEMPERATURE_WAIT SENSOR=extruder",
    ] {
        refused(&mut w, over, true);
    }
    // No heater at all, or a line Klipper would read another way.
    for bad in [
        "SET_HEATER_TEMPERATURE TARGET=200",
        "SET_HEATER_TEMPERATURE HEATER=extruder TARGET=\"200",
        "SET_HEATER_TEMPERATURE HEATER=extruder 200",
        "SET_HEATER_TEMPERATURE=5 HEATER=extruder TARGET=999",
    ] {
        refused(&mut w, bad, false);
    }
    // The caps of a standing token are the lower ones: the M rules' limits.
    let mut w = World::new();
    w.enable_auto_approve();
    let mut gate = World::gate();
    w.set_file("SET_HEATER_TEMPERATURE HEATER=extruder TARGET=231\nG28\n");
    let start = w.standing_start();
    assert_rejected(
        &w.check(&mut gate, &start),
        Rule::GcodeScan,
        RejectReason::GcodeScan,
    );
}

#[test]
fn klipper_chamber_heater_refused() {
    let mut w = world();
    for hot in [
        "SET_HEATER_TEMPERATURE HEATER=chamber TARGET=40",
        "SET_HEATER_TEMPERATURE HEATER=chamber_heater TARGET=1",
        "SET_HEATER_TEMPERATURE HEATER=\"heater_generic chamber\" TARGET=50",
        "SET_HEATER_TEMPERATURE HEATER=dryer TARGET=60",
        "TEMPERATURE_WAIT SENSOR=\"temperature_sensor chamber\" MINIMUM=35",
    ] {
        refused(&mut w, hot, true);
    }
    // Off is always allowed, as `M141 S0` is.
    passes(&mut w, "SET_HEATER_TEMPERATURE HEATER=chamber TARGET=0");
    // An allowed macro's CHAMBER parameter above 0 is refused too.
    w.set_printer(|p| p.safety.allowed_macros = vec!["START_PRINT".into()]);
    refused(&mut w, "START_PRINT CHAMBER_TEMP=45", true);
    passes(&mut w, "START_PRINT CHAMBER_TEMP=0");
}

#[test]
fn klipper_unknown_macro_refused() {
    let mut w = world();
    for unknown in [
        "START_PRINT",
        "START_PRINT EXTRUDER=200 BED=60",
        "my_macro",
        "_CLEAN_NOZZLE",
        "FIRMWARE_RESTART",
        "SAVE_CONFIG",
        "PID_CALIBRATE HEATER=extruder TARGET=200",
        "SET_GCODE_OFFSET Z_ADJUST=0.1",
        "SET_GCODE_OFFSET Z=2.5",
        "SET_GCODE_OFFSET Z=0.1 MOVE=1",
        "BED_MESH_PROFILE SAVE=default",
        "BED_MESH_PROFILE LOAD=default REMOVE=old",
        "SET_VELOCITY_LIMIT VELOCITY=-1",
        "SET_VELOCITY_LIMIT VELOCITY=fast",
        "SET_VELOCITY_LIMIT SPEED=100",
        "SDCARD_PRINT_FILE FILENAME=other.gcode",
        // Read another way by Klipper (it would run MACRO2), or not at all.
        "MACRO2B",
        "n10 START_PRINT",
        "RESPOND MSG=\"unclosed",
        "RESPOND MSG",
        // Klipper stops reading at the comment: the quote is open.
        "RESPOND MSG=\"Layer 3; 50% done\"",
    ] {
        refused(&mut w, unknown, false);
    }
    // Allowing a name does not reach past the never-allowed list.
    w.set_printer(|p| p.safety.allowed_macros = vec!["SDCARD_PRINT_FILE".into()]);
    refused(&mut w, "SDCARD_PRINT_FILE FILENAME=other.gcode", false);
    // Nor past an allowed command's own limits.
    w.set_printer(|p| p.safety.allowed_macros = vec!["SET_GCODE_OFFSET".into()]);
    refused(&mut w, "SET_GCODE_OFFSET Z=5", false);
}

#[test]
fn klipper_allowed_macro_temperatures_checked() {
    let mut w = world();
    w.set_printer(|p| {
        p.safety.allowed_macros = vec![
            "start_print".into(),
            "END_PRINT".into(),
            "PID_CALIBRATE".into(),
        ]
    });
    for ok in [
        "START_PRINT",
        "start_print EXTRUDER=250 BED=100",
        "START_PRINT EXTRUDER_TEMP=215 BED_TEMP=60 CHAMBER=0",
        "START_PRINT HOTEND=200 NOZZLE_TEMP=210 MATERIAL=PLA LAYERS=200",
        "START_PRINT EXTRUDER=extruder1 TOOL=1",
        "START_PRINT PRINT_MIN=10,10 PRINT_MAX=200,200",
        "END_PRINT",
        "PID_CALIBRATE HEATER=extruder TARGET=220",
        // A bare TARGET (ADR-0053): the heater HEATER= names, else the nozzle.
        "START_PRINT TARGET=215",
        "START_PRINT HEATER=heater_bed TARGET=100",
        "START_PRINT TARGET=extruder",
    ] {
        passes(&mut w, ok);
    }
    for hot in [
        "START_PRINT EXTRUDER=260",
        "START_PRINT BED=110",
        "START_PRINT EXTRUDER_TEMP=251 BED_TEMP=60",
        "START_PRINT HOTEND_TEMP=300",
        "START_PRINT NOZZLE=999",
        "START_PRINT FIRST_LAYER_TEMP=255",
        // BED and TEMP: both caps apply.
        "START_PRINT BED_TEMP=150",
        "START_PRINT CHAMBER=40",
        // Values that look like numbers but are not plain decimals.
        "START_PRINT EXTRUDER=2.6e2",
        "START_PRINT EXTRUDER=inf",
        "START_PRINT EXTRUDER=nan",
        "START_PRINT EXTRUDER=250_0",
        "START_PRINT EXTRUDER=0x1F4",
        "START_PRINT EXTRUDER=\" 260\"",
        "START_PRINT EXTRUDER=200 EXTRUDER=300",
        // Unicode upper case, as Klipper's: `ﬅ` is ST, so this is
        // FIRST_TEMP to Klipper.
        "START_PRINT FIR\u{fb05}_TEMP=300",
        "PID_CALIBRATE HEATER=extruder TARGET=300",
        "PID_CALIBRATE HEATER=chamber TARGET=40",
        "START_PRINT TARGET=260",
        "START_PRINT PREHEAT_TARGET=300",
        "START_PRINT HEATER=heater_bed TARGET=110",
        "START_PRINT HEATER=chamber TARGET=40",
        "START_PRINT TARGET=2.6e2",
    ] {
        refused(&mut w, hot, true);
    }
}

#[test]
fn klipper_allow_list_passes() {
    let mut w = world();
    for ok in [
        "EXCLUDE_OBJECT_DEFINE NAME=M24_nut.stl CENTER=110,110 POLYGON=[[100,100],[120,100],[120,120]]",
        "EXCLUDE_OBJECT_START NAME=M24_nut.stl",
        "EXCLUDE_OBJECT_END NAME=M24_nut.stl",
        "EXCLUDE_OBJECT NAME=part_2",
        "SET_PRINT_STATS_INFO TOTAL_LAYER=120",
        "SET_PRINT_STATS_INFO CURRENT_LAYER=3",
        "SET_PRESSURE_ADVANCE ADVANCE=0.04",
        "SET_VELOCITY_LIMIT VELOCITY=300 ACCEL=5000 ACCEL_TO_DECEL=2500 SQUARE_CORNER_VELOCITY=5",
        "SET_VELOCITY_LIMIT MINIMUM_CRUISE_RATIO=0.5",
        "BED_MESH_PROFILE LOAD=default",
        "SET_GCODE_OFFSET Z=-0.05",
        "SET_GCODE_OFFSET Z=2",
        "SET_FAN_SPEED FAN=nevermore SPEED=0.5",
        "RESPOND MSG=\"Layer 3, 50% done\"",
        "RESPOND TYPE=echo MSG='hello world'",
        "SET_IDLE_TIMEOUT TIMEOUT=600",
        "M486 S1 A\"part\"",
        "M486 S-1",
    ] {
        passes(&mut w, ok);
    }
    // SET_VELOCITY_LIMIT within what the printer reported, when known.
    w.set_printer(|p| {
        p.capabilities.max_feedrate_mm_s = Some(refab_config::AxisLimits {
            x: 300.0,
            y: 250.0,
            z: 15.0,
            e: None,
        });
        p.capabilities.max_accel_mm_s2 = Some(refab_config::AxisLimits {
            x: 3000.0,
            y: 3000.0,
            z: 100.0,
            e: None,
        });
    });
    passes(&mut w, "SET_VELOCITY_LIMIT VELOCITY=250 ACCEL=3000");
    for over in [
        "SET_VELOCITY_LIMIT VELOCITY=251",
        "SET_VELOCITY_LIMIT ACCEL=3001",
        "SET_VELOCITY_LIMIT ACCEL_TO_DECEL=4000",
    ] {
        refused(&mut w, over, false);
    }
    w.set_printer(|p| p.machine.max_speed_mm_s = Some(200));
    refused(&mut w, "SET_VELOCITY_LIMIT VELOCITY=201", false);
}

/// A CR inside a line: Marlin reads two lines, Klipper one (it ends lines at
/// LF only). Both readings are checked.
#[test]
fn klipper_line_joined_by_a_cr_is_checked_whole() {
    let mut w = world();
    w.set_printer(|p| p.safety.allowed_macros = vec!["START_PRINT".into()]);
    let mut gate = World::gate();
    w.set_file("G28\nSTART_PRINT\rX=1 EXTRUDER_TEMP=999\nG1 X1\n");
    let start = w.start();
    assert_rejected(
        &w.check(&mut gate, &start),
        Rule::GcodeScan,
        RejectReason::GcodeScan,
    );
    // CRLF files are ordinary.
    let mut gate = World::gate();
    w.set_file("G28\r\nSTART_PRINT EXTRUDER_TEMP=200\r\nM104 S0\r\n");
    let start = w.start();
    assert!(w.check(&mut gate, &start).is_accepted());
}
