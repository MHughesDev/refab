//! A fake slicer for the slicing tests (P1-10; never shipped, never
//! bundled). It answers like OrcaSlicer or PrusaSlicer, by its own file
//! name (`orca…` or anything else), so a test copies it to
//! `orca-slicer[.exe]` or `prusa-slicer-console[.exe]`.
//!
//! - `--help` prints the slicer's banner.
//! - Otherwise it appends its arguments (one JSON array per line) to
//!   `<program>.args`, reads the config Refab wrote (`--load` for
//!   PrusaSlicer, `--load-settings` and `--load-filaments` for
//!   OrcaSlicer), and writes G-code where it was told (`--output`, or
//!   `<--outputdir>/plate_1.gcode`) with the temperatures, layer height and
//!   material of that config and the comments a real slicer writes.
//!
//! What it does is set by `<program>.mode` next to it (default `ok`):
//! `ok`; `fail` (an error on stderr, exit 1); `hang` (sleeps 10 minutes,
//! with a child that sleeps too); `crash` (aborts); `crash_once` (aborts
//! on its first run, then `ok`); `empty` (exits 0, writes nothing);
//! `hot` (`ok` with a 300 °C nozzle); `outside` (`ok` with a move far
//! outside any bed); `env` (`ok`, and writes its environment's names to
//! `<program>.env`).

use std::io::Write;
use std::path::{Path, PathBuf};

fn sibling(ext: &str) -> PathBuf {
    let exe = std::env::current_exe().expect("own path");
    exe.with_extension(ext)
}

fn arg_after(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1).cloned())
}

/// `key = value` lines of a PrusaSlicer `.ini`.
fn ini(path: &Path) -> std::collections::HashMap<String, String> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
        .collect()
}

/// A setting of OrcaSlicer's JSON config: a string or the first of a list.
fn json_value(paths: &[&str], key: &str) -> Option<String> {
    for p in paths {
        let text = std::fs::read_to_string(p).ok()?;
        let v: serde_json::Value = serde_json::from_str(&text).ok()?;
        match &v[key] {
            serde_json::Value::String(s) => return Some(s.clone()),
            serde_json::Value::Array(a) => {
                if let Some(s) = a.first().and_then(|s| s.as_str()) {
                    return Some(s.to_owned());
                }
            }
            _ => {}
        }
    }
    None
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let exe = std::env::current_exe().expect("own path");
    let stem = exe
        .file_stem()
        .map(|s| s.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let orca = stem.contains("orca");
    if args.first().map(String::as_str) == Some("--help") {
        if orca {
            println!(
                "OrcaSlicer-02.01.01-fake:\nUsage: orca-slicer [ OPTIONS ] [ file.3mf/file.stl ... ]"
            );
        } else {
            println!(
                "PrusaSlicer-2.8.1+fake-202409181416 based on Slic3r (with GUI support)\nUsage: prusa-slicer [ ACTIONS ] [ TRANSFORM ] [ OPTIONS ] [ file.stl ... ]"
            );
        }
        return;
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(sibling("args"))
    {
        let _ = writeln!(f, "{}", serde_json::to_string(&args).unwrap_or_default());
    }
    let mode = std::fs::read_to_string(sibling("mode"))
        .map(|m| m.trim().to_owned())
        .unwrap_or_else(|_| "ok".into());
    let mode = if mode == "crash_once" {
        let count = sibling("count");
        if count.exists() {
            "ok".to_owned()
        } else {
            let _ = std::fs::write(&count, "1");
            "crash".to_owned()
        }
    } else {
        mode
    };
    match mode.as_str() {
        "fail" => {
            eprintln!("Loading model...");
            eprintln!("Error: Objects could not fit on the bed");
            std::process::exit(1);
        }
        "hang" => {
            if let Some(pid_file) = Some(sibling("pid")) {
                let _ = std::fs::write(pid_file, std::process::id().to_string());
            }
            std::thread::sleep(std::time::Duration::from_secs(600));
            return;
        }
        "crash" => std::process::abort(),
        "empty" => return,
        "env" => {
            let names: Vec<String> = std::env::vars_os()
                .map(|(k, _)| k.to_string_lossy().into_owned())
                .collect();
            let _ = std::fs::write(sibling("env"), names.join("\n"));
        }
        _ => {}
    }
    let model = args.last().cloned().unwrap_or_default();
    if !Path::new(&model).is_file() {
        eprintln!("Error: no model");
        std::process::exit(2);
    }
    let (nozzle, bed, layer, material, nozzle_d) = if orca {
        let settings = arg_after(&args, "--load-settings").unwrap_or_default();
        let filaments = arg_after(&args, "--load-filaments").unwrap_or_default();
        let mut files: Vec<&str> = settings.split(';').collect();
        files.push(&filaments);
        (
            json_value(&files, "nozzle_temperature").unwrap_or_default(),
            json_value(&files, "hot_plate_temp").unwrap_or_default(),
            json_value(&files, "layer_height").unwrap_or_default(),
            json_value(&files, "filament_type").unwrap_or_default(),
            json_value(&files, "nozzle_diameter").unwrap_or_default(),
        )
    } else {
        let cfg = ini(Path::new(&arg_after(&args, "--load").unwrap_or_default()));
        let get = |k: &str| cfg.get(k).cloned().unwrap_or_default();
        (
            get("temperature"),
            get("bed_temperature"),
            get("layer_height"),
            get("filament_type"),
            get("nozzle_diameter"),
        )
    };
    let nozzle = if mode == "hot" { "300".into() } else { nozzle };
    let mut g = String::new();
    g.push_str("; generated by the Refab test fake slicer\n");
    g.push_str(&format!(
        "M140 S{bed}\nM104 S{nozzle}\nG28\nM190 S{bed}\nM109 S{nozzle}\n"
    ));
    g.push_str("G90\nM82\nG92 E0\nG1 Z0.3 F3000\nG1 X100 Y100 F3000\nG1 X120 Y100 E1.0\nG1 X120 Y120 E2.0\n");
    if mode == "outside" {
        g.push_str("G1 X900 Y100\n");
    }
    g.push_str("M104 S0\nM140 S0\nM84\n");
    g.push_str("; filament used [mm] = 1234.56\n; filament used [g] = 3.71\n");
    g.push_str("; estimated printing time (normal mode) = 12m 3s\n");
    g.push_str(&format!(
        "; filament_type = {material}\n; layer_height = {layer}\n; nozzle_diameter = {nozzle_d}\n"
    ));
    let out = if orca {
        PathBuf::from(arg_after(&args, "--outputdir").unwrap_or_default()).join("plate_1.gcode")
    } else {
        PathBuf::from(arg_after(&args, "--output").unwrap_or_default())
    };
    if std::fs::write(&out, g).is_err() {
        eprintln!("Error: cannot write the output");
        std::process::exit(3);
    }
}
