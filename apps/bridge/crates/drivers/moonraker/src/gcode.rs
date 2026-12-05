//! The G-code the driver builds (typed controls) or checks (job files, raw
//! lines) before anything reaches `printer/gcode/script` or an upload (spec:
//! `moonraker` specifics › Commands).

use std::path::Path;

use refab_driver::{Axes, Capabilities, Heater, RelativeMove};
use tokio::io::AsyncBufReadExt;

use crate::caps::HeaterNames;
use crate::config::{TempCaps, check_target};

/// The name a job is uploaded under: `refab-<job_id>.gcode`, with anything
/// but letters, digits, `-` and `_` replaced by `_`.
pub fn remote_name(job_id: &str) -> String {
    let safe: String = job_id
        .chars()
        .take(80)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("refab-{safe}.gcode")
}

/// A number as G-code wants it: no exponent, at most three decimals.
pub fn fmt_num(v: f32) -> String {
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.to_owned() }
}

/// `SET_HEATER_TEMPERATURE` for one of Klipper's heater objects.
pub fn heater_script(object: &str, celsius: f32) -> String {
    let name = object.strip_prefix("heater_generic ").unwrap_or(object);
    format!(
        "SET_HEATER_TEMPERATURE HEATER={name} TARGET={}",
        fmt_num(celsius)
    )
}

/// `G28` with the axes asked for.
pub fn home_script(axes: Axes) -> String {
    let mut s = String::from("G28");
    for (on, a) in [(axes.x, " X"), (axes.y, " Y"), (axes.z, " Z")] {
        if on {
            s.push_str(a);
        }
    }
    s
}

/// A relative move that puts the printer's positioning modes back after.
pub fn move_script(mv: &RelativeMove) -> String {
    let mut g1 = String::from("G1");
    for (letter, v) in [('X', mv.x_mm), ('Y', mv.y_mm), ('Z', mv.z_mm)] {
        if v != 0.0 {
            g1.push_str(&format!(" {letter}{}", fmt_num(v)));
        }
    }
    g1.push_str(&format!(" F{}", fmt_num(mv.feedrate_mm_min)));
    format!("SAVE_GCODE_STATE NAME=refab_move\nG91\n{g1}\nRESTORE_GCODE_STATE NAME=refab_move")
}

/// Checks a raw line for `send_gcode`: exactly one line, no control
/// characters, not `M112`. Returns the trimmed line.
pub fn check_raw_line(line: &str) -> Result<String, String> {
    if line.contains(['\n', '\r']) {
        return Err("raw G-code must be exactly one line".into());
    }
    if line.chars().any(char::is_control) {
        return Err("raw G-code must not contain control characters".into());
    }
    let code = strip_comment(line);
    if code.is_empty() {
        return Err("no G-code on the line".into());
    }
    if first_word(code).eq_ignore_ascii_case("M112") {
        return Err("use emergency stop, not raw M112".into());
    }
    Ok(code.to_owned())
}

fn strip_comment(line: &str) -> &str {
    line.split(';').next().unwrap_or("").trim()
}

fn first_word(code: &str) -> &str {
    code.split_whitespace().next().unwrap_or("")
}

/// Reads a job file once (spec: Commands): it must hold G-code, and no
/// heater command above that heater's limit (`max_temp_c`, and the
/// person's cap when `user` is given). Returns its size.
pub async fn scan(
    path: &Path,
    caps: &Capabilities,
    heaters: &HeaterNames,
    user: Option<TempCaps>,
) -> Result<u64, String> {
    let meta = tokio::fs::metadata(path)
        .await
        .map_err(|e| format!("cannot read the job file: {e}"))?;
    let file = tokio::fs::File::open(path)
        .await
        .map_err(|e| format!("cannot read the job file: {e}"))?;
    let mut lines = tokio::io::BufReader::new(file).lines();
    let mut any = false;
    let mut n = 0u64;
    while let Some(line) = lines
        .next_line()
        .await
        .map_err(|e| format!("the job file is not text G-code: {e}"))?
    {
        n += 1;
        let code = strip_comment(&line);
        if code.is_empty() {
            continue;
        }
        any = true;
        check_heater_line(code, caps, heaters, user).map_err(|e| format!("line {n}: {e}"))?;
    }
    if !any {
        return Err("the job file has no G-code".into());
    }
    Ok(meta.len())
}

/// A heater command's targets against the printer's own maximums and,
/// when given, the person's caps.
pub fn check_heater_line(
    code: &str,
    caps: &Capabilities,
    heaters: &HeaterNames,
    user: Option<TempCaps>,
) -> Result<(), String> {
    let mut words = code.split_whitespace();
    let cmd = words.next().unwrap_or("").to_ascii_uppercase();
    let rest: Vec<&str> = words.collect();
    let letter = |l: char| -> Vec<f32> {
        rest.iter()
            .filter_map(|w| {
                let mut c = w.chars();
                (c.next()?.eq_ignore_ascii_case(&l))
                    .then(|| c.as_str().parse::<f32>().ok())
                    .flatten()
            })
            .collect()
    };
    let check = |heater: Heater, values: Vec<f32>| -> Result<(), String> {
        for v in values {
            if v == 0.0 {
                continue;
            }
            check_target(caps, user, heater, v)?;
        }
        Ok(())
    };
    match cmd.as_str() {
        "M104" | "M109" => {
            let values = [letter('S'), letter('R')].concat();
            match letter('T').first() {
                Some(t) if t.fract() == 0.0 && *t >= 0.0 && *t < 256.0 => {
                    check(Heater::Nozzle(*t as u8), values)
                }
                Some(_) => Err("bad tool number".into()),
                // No tool: check against every nozzle (the active one is not known).
                None => {
                    for n in 0..caps.nozzle_count {
                        check(Heater::Nozzle(n), values.clone())?;
                    }
                    Ok(())
                }
            }
        }
        "M140" | "M190" => check(Heater::Bed, [letter('S'), letter('R')].concat()),
        "M141" | "M191" => check(Heater::Chamber, [letter('S'), letter('R')].concat()),
        "SET_HEATER_TEMPERATURE" => {
            let param = |key: &str| {
                rest.iter().find_map(|w| {
                    let (k, v) = w.split_once('=')?;
                    k.eq_ignore_ascii_case(key).then_some(v)
                })
            };
            let (Some(name), Some(target)) = (param("HEATER"), param("TARGET")) else {
                return Ok(());
            };
            let target: f32 = target.parse().map_err(|_| "bad TARGET".to_owned())?;
            let heater = heaters.heater_of(name).or_else(|| {
                heaters
                    .chamber
                    .as_deref()
                    .and_then(|c| c.strip_prefix("heater_generic "))
                    .filter(|c| c.eq_ignore_ascii_case(name))
                    .map(|_| Heater::Chamber)
            });
            match heater {
                Some(h) => check(h, vec![target]),
                // A heater Refab does not model, with the person's caps
                // given: refused above 0, like a chamber (ADR-0050).
                None if user.is_some() && target != 0.0 => {
                    Err(format!("{name} is not a heater Refab may set (only off)"))
                }
                // Without them: Klipper's own max_temp applies.
                None => Ok(()),
            }
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::caps::{KlipperConfig, capabilities};
    use crate::config::MoonrakerConfig;
    use crate::fixtures;

    fn voron() -> (Capabilities, HeaterNames) {
        let v: serde_json::Value = serde_json::from_str(fixtures::CONFIGFILE_VORON).unwrap();
        let k = KlipperConfig::from_query(&v["result"]).unwrap();
        (
            capabilities(None, Some(&k), &[], &MoonrakerConfig::default()),
            k.heater_names(),
        )
    }

    #[test]
    fn scripts() {
        assert_eq!(remote_name("job 1/../x"), "refab-job_1____x.gcode");
        assert_eq!(fmt_num(200.0), "200");
        assert_eq!(fmt_num(-1.25), "-1.25");
        assert_eq!(fmt_num(-0.0001), "0");
        assert_eq!(
            heater_script("extruder", 210.5),
            "SET_HEATER_TEMPERATURE HEATER=extruder TARGET=210.5"
        );
        assert_eq!(
            heater_script("heater_generic chamber_heater", 50.0),
            "SET_HEATER_TEMPERATURE HEATER=chamber_heater TARGET=50"
        );
        assert_eq!(home_script(Axes::ALL), "G28 X Y Z");
        assert_eq!(
            move_script(&RelativeMove {
                x_mm: 1.0,
                y_mm: 0.0,
                z_mm: -0.5,
                feedrate_mm_min: 600.0
            }),
            "SAVE_GCODE_STATE NAME=refab_move\nG91\nG1 X1 Z-0.5 F600\nRESTORE_GCODE_STATE NAME=refab_move"
        );
    }

    #[test]
    fn raw_lines() {
        assert_eq!(check_raw_line("M105 ; temps").unwrap(), "M105");
        for bad in [
            "M105\nM500",
            "M105\r",
            "G28\u{0}",
            "",
            " ; only a comment",
            "M112",
            "m112",
        ] {
            assert!(check_raw_line(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn heater_lines_against_the_printers_maximums() {
        let (caps, heaters) = voron();
        for ok in [
            "M104 S290",
            "M109 S240 T0",
            "M140 S120",
            "M190 R100",
            "M141 S60",
            "M104 S0 T3",
            "SET_HEATER_TEMPERATURE HEATER=extruder TARGET=250",
            "SET_HEATER_TEMPERATURE HEATER=chamber_heater TARGET=70",
            "SET_HEATER_TEMPERATURE HEATER=dryer TARGET=90",
            "G1 X10 S300",
        ] {
            assert_eq!(check_heater_line(ok, &caps, &heaters, None), Ok(()), "{ok}");
        }
        for bad in [
            "M104 S291",
            "M109 R300",
            "M140 S121",
            "M191 S71",
            "M104 S200 T1",
            "SET_HEATER_TEMPERATURE HEATER=heater_bed TARGET=150",
            "set_heater_temperature heater=extruder target=400",
            "M104 S-5",
        ] {
            assert!(
                check_heater_line(bad, &caps, &heaters, None).is_err(),
                "{bad}"
            );
        }
    }

    #[tokio::test]
    async fn scan_refuses_empty_files_and_hot_lines() {
        let (caps, heaters) = voron();
        let dir = std::env::temp_dir().join(format!("refab-moonraker-scan-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let write = |name: &str, text: &str| {
            let p = dir.join(name);
            std::fs::write(&p, text).unwrap();
            p
        };
        let ok = write(
            "ok.gcode",
            "; sliced\nM140 S60\nM104 S215\nG28\nG1 X10 Y10\n",
        );
        assert_eq!(scan(&ok, &caps, &heaters, None).await, Ok(43));
        let empty = write("empty.gcode", "; nothing\n\n   \n");
        assert!(
            scan(&empty, &caps, &heaters, None)
                .await
                .unwrap_err()
                .contains("no G-code")
        );
        let hot = write("hot.gcode", "G28\nM104 S320\n");
        assert!(
            scan(&hot, &caps, &heaters, None)
                .await
                .unwrap_err()
                .starts_with("line 2")
        );
        assert!(
            scan(&dir.join("missing.gcode"), &caps, &heaters, None)
                .await
                .is_err()
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
