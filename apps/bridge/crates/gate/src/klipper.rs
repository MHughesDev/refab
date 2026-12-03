//! Klipper's extended commands and macros (ADR-0050; safety policy, gate
//! rule 10, "Klipper's extended commands and macros").
//!
//! A line whose first word is a name (`SET_HEATER_TEMPERATURE HEATER=extruder
//! TARGET=200`, `START_PRINT EXTRUDER=215`) is read the way Klipper reads it
//! (`klippy/gcode.py`, described here from its documented behaviour): the
//! command is found on the upper-cased line, the parameters on the original
//! one, up to the first `#`, `*` or `;`, split like a POSIX shell. A line the
//! gate cannot read exactly as Klipper would is refused. Then the heater
//! commands are checked against the caps, a short list passes, and any other
//! command needs the person's `safety.allowed_macros`.

use crate::scan::{Heater, ScanPolicy, Violation, check_temp_value, plain_decimal};

/// Extended commands that pass without the person naming them: no heat or
/// motion risk beyond ordinary G-code (ADR-0050). Some have their own limits
/// below (`SET_VELOCITY_LIMIT`, `BED_MESH_PROFILE`, `SET_GCODE_OFFSET`).
pub const ALLOWED: &[&str] = &[
    "EXCLUDE_OBJECT_DEFINE",
    "EXCLUDE_OBJECT_START",
    "EXCLUDE_OBJECT_END",
    "EXCLUDE_OBJECT",
    "SET_PRINT_STATS_INFO",
    "SET_PRESSURE_ADVANCE",
    "SET_VELOCITY_LIMIT",
    "BED_MESH_PROFILE",
    "SET_GCODE_OFFSET",
    "SET_FAN_SPEED",
    "RESPOND",
    "SET_IDLE_TIMEOUT",
];

/// Extended commands refused whatever the person allowed: `SDCARD_PRINT_FILE`
/// starts a file on the printer the scan has not seen (like `M23`, `M24`,
/// `M32`).
pub const NEVER_ALLOWED: &[&str] = &["SDCARD_PRINT_FILE"];

/// The heater commands, always checked against the caps.
const HEATER_COMMANDS: &[&str] = &["SET_HEATER_TEMPERATURE", "TEMPERATURE_WAIT"];

/// Largest `SET_GCODE_OFFSET Z=` either way, mm.
pub const MAX_GCODE_OFFSET_Z_MM: f64 = 2.0;

/// Longest command name quoted in a refusal.
const NAME_IN_MESSAGE: usize = 64;

/// How a line reads.
#[derive(Debug, PartialEq)]
pub(crate) enum Line {
    /// A `G`, `M` or `T` code (or nothing): the `M` rules read it.
    Traditional,
    /// An extended command: its upper-case name and its parameters, keys
    /// upper-cased, in order (a key given twice appears twice).
    Extended {
        name: String,
        params: Vec<(String, String)>,
    },
    /// A line that names an extended command but cannot be read for sure.
    Unreadable { name: String, why: &'static str },
}

/// Python's `str.isspace`, which Klipper's `strip()` and `\s` use.
fn py_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

fn short(name: &str) -> String {
    name.chars().take(NAME_IN_MESSAGE).collect()
}

/// `re.split('([A-Z_]+|[A-Z*])', s)`: the text between tokens at even
/// indices, the tokens (runs of `A`–`Z` and `_`, or a single `*`) at odd ones.
fn split_parts(s: &str) -> Vec<String> {
    let mut parts = vec![String::new()];
    let mut in_run = false;
    for c in s.chars() {
        if c.is_ascii_uppercase() || c == '_' {
            if in_run {
                parts.last_mut().expect("never empty").push(c);
            } else {
                parts.push(c.to_string());
                in_run = true;
            }
        } else if c == '*' {
            if in_run {
                parts.push(String::new());
            }
            parts.push("*".into());
            parts.push(String::new());
            in_run = false;
        } else {
            if in_run {
                parts.push(String::new());
                in_run = false;
            }
            parts.last_mut().expect("never empty").push(c);
        }
    }
    if in_run {
        parts.push(String::new());
    }
    parts
}

/// The command Klipper looks up for a stripped line, and the token it starts
/// with: `''.join(parts[3:5])` after a leading `N` line number, else
/// `''.join(parts[:3])`, stripped. `None` for a line with no token.
fn klipper_command(stripped: &str) -> Option<(String, String, bool)> {
    let up = stripped.to_uppercase();
    let parts = split_parts(&up);
    let get = |i: usize| parts.get(i).map_or("", String::as_str);
    if parts.len() < 2 {
        return None;
    }
    let (prefix_empty, token, cmd) = if get(0).is_empty() && get(1) == "N" {
        (true, get(3), format!("{}{}", get(3), get(4)))
    } else {
        (
            get(0).trim_matches(py_space).is_empty(),
            get(1),
            format!("{}{}{}", get(0), get(1), get(2)),
        )
    };
    Some((
        cmd.trim_matches(py_space).to_owned(),
        token.to_owned(),
        prefix_empty,
    ))
}

/// Klipper's extended-command pattern on the original line:
/// `^\s*(?:N[0-9]+\s*)?(?P<cmd>[a-zA-Z_][a-zA-Z0-9_]+)(?:\s+|$)(?P<args>[^#*;]*?)\s*(?:[#*;].*)?$`.
/// Returns the name and the arguments, or `None` where it does not match.
fn extended_match(stripped: &str) -> Option<(&str, &str)> {
    fn name_at(s: &str) -> Option<(&str, &str)> {
        let mut chars = s.char_indices();
        let (_, first) = chars.next()?;
        if !(first.is_ascii_alphabetic() || first == '_') {
            return None;
        }
        let end = s
            .char_indices()
            .find(|(_, c)| !(c.is_ascii_alphanumeric() || *c == '_'))
            .map_or(s.len(), |(i, _)| i);
        if end < 2 {
            return None;
        }
        let (name, rest) = s.split_at(end);
        match rest.chars().next() {
            None => Some((name, rest)),
            Some(c) if py_space(c) => Some((name, rest.trim_start_matches(py_space))),
            Some(_) => None,
        }
    }
    let with_number = stripped.strip_prefix('N').and_then(|rest| {
        let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        (digits > 0).then(|| rest[digits..].trim_start_matches(py_space))
    });
    let (name, rest) = with_number
        .and_then(name_at)
        .or_else(|| name_at(stripped))?;
    let args_end = rest.find(['#', '*', ';']).unwrap_or(rest.len());
    Some((name, rest[..args_end].trim_end_matches(py_space)))
}

/// Python's `shlex.split(s)` (POSIX mode, no comments). `None` where it
/// raises (an unclosed quote, a trailing escape).
fn shlex_split(s: &str) -> Option<Vec<String>> {
    let space = |c: char| matches!(c, ' ' | '\t' | '\r' | '\n');
    let mut out = Vec::new();
    let mut chars = s.chars().peekable();
    loop {
        while chars.next_if(|c| space(*c)).is_some() {}
        if chars.peek().is_none() {
            return Some(out);
        }
        let mut token = String::new();
        while let Some(c) = chars.next() {
            match c {
                c if space(c) => break,
                '\\' => token.push(chars.next()?),
                '\'' => loop {
                    match chars.next()? {
                        '\'' => break,
                        c => token.push(c),
                    }
                },
                '"' => loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' => match chars.next()? {
                            c @ ('"' | '\\') => token.push(c),
                            c => {
                                token.push('\\');
                                token.push(c);
                            }
                        },
                        c => token.push(c),
                    }
                },
                c => token.push(c),
            }
        }
        out.push(token);
    }
}

/// Read one command part (the text before `;`).
pub(crate) fn read(command: &[u8]) -> Line {
    let text = String::from_utf8_lossy(command);
    let stripped = text.trim_matches(py_space);
    let Some((cmd, token, prefix_empty)) = klipper_command(stripped) else {
        return Line::Traditional;
    };
    // A single letter (with its number) is a G, M or T code; a stray
    // character before the first word makes Klipper look up nothing.
    if !prefix_empty || (token.len() < 2 && token != "_") {
        return Line::Traditional;
    }
    let unreadable = |why| Line::Unreadable {
        name: short(&cmd),
        why,
    };
    let Some((name, args)) = extended_match(stripped) else {
        return unreadable("Klipper would not read the command the way the gate does");
    };
    if name.to_ascii_uppercase() != cmd {
        return unreadable("Klipper would read another command than the gate does");
    }
    let Some(tokens) = shlex_split(args) else {
        return unreadable("its parameters have an unclosed quote or escape");
    };
    let mut params = Vec::with_capacity(tokens.len());
    for t in tokens {
        let Some((key, value)) = t.split_once('=') else {
            return unreadable("a parameter has no =");
        };
        params.push((key.to_uppercase(), value.to_owned()));
    }
    Line::Extended { name: cmd, params }
}

fn refused(name: &str, why: impl Into<String>) -> Violation {
    Violation::ExtendedRefused {
        command: short(name),
        why: why.into(),
    }
}

fn values<'p>(params: &'p [(String, String)], key: &'p str) -> impl Iterator<Item = &'p str> {
    params
        .iter()
        .filter(move |(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

/// A heater or sensor Klipper names: `extruder`, `extruder1`… a nozzle,
/// `heater_bed` the bed, anything else a chamber (refused above 0 in v1).
fn heater_of(name: &str) -> Heater {
    let lower = name.to_ascii_lowercase();
    if lower == "heater_bed" {
        return Heater::Bed;
    }
    match lower.strip_prefix("extruder") {
        Some(n) if n.chars().all(|c| c.is_ascii_digit()) => Heater::Nozzle,
        _ => Heater::Chamber,
    }
}

fn temperature(name: &str, key: &str, value: &str) -> Result<f64, Violation> {
    plain_decimal(value.as_bytes()).ok_or_else(|| Violation::ExtendedUnreadableTemp {
        command: short(name),
        key: short(key),
    })
}

fn check_heat(
    name: &str,
    heater: Heater,
    value: f64,
    policy: &ScanPolicy,
) -> Result<(), Violation> {
    check_temp_value(heater, value, policy).map_err(|limit_c| Violation::ExtendedOverCap {
        command: short(name),
        heater,
        value_c: value,
        limit_c,
    })
}

/// `heater_key` names the heater(s); every value of each of `target_keys`
/// (at least one required) is checked against every heater named.
fn check_heater_command(
    name: &str,
    params: &[(String, String)],
    heater_key: &str,
    target_keys: &[&str],
    policy: &ScanPolicy,
) -> Result<(), Violation> {
    let heaters: Vec<Heater> = values(params, heater_key).map(heater_of).collect();
    if heaters.is_empty() {
        return Err(refused(name, format!("{heater_key} is missing")));
    }
    let mut targets = Vec::new();
    for key in target_keys {
        for v in values(params, key) {
            targets.push(temperature(name, key, v)?);
        }
    }
    if targets.is_empty() {
        return Err(Violation::ExtendedUnreadableTemp {
            command: short(name),
            key: target_keys.join(" or "),
        });
    }
    for heater in heaters {
        for &t in &targets {
            check_heat(name, heater, t, policy)?;
        }
    }
    Ok(())
}

/// Every value of the allowed keys is a plain decimal at least 0 and at
/// most its limit; any other key is refused.
fn check_numbers(
    name: &str,
    params: &[(String, String)],
    allowed: &[(&str, Option<f64>, Option<f64>)],
) -> Result<(), Violation> {
    for (key, value) in params {
        let Some((_, min, max)) = allowed.iter().find(|(k, _, _)| k == key) else {
            return Err(refused(name, format!("{} is not allowed here", short(key))));
        };
        let v = plain_decimal(value.as_bytes())
            .filter(|v| v.is_finite())
            .ok_or_else(|| refused(name, format!("{key} is not a plain number")))?;
        if min.is_some_and(|m| v < m) || max.is_some_and(|m| v > m) {
            return Err(refused(
                name,
                format!("{key}={v} is outside what this printer allows"),
            ));
        }
    }
    Ok(())
}

/// The allow-list's own limits.
fn check_allowed(
    name: &str,
    params: &[(String, String)],
    policy: &ScanPolicy,
) -> Result<(), Violation> {
    let m = &policy.motion;
    match name {
        "SET_VELOCITY_LIMIT" => check_numbers(
            name,
            params,
            &[
                ("VELOCITY", Some(0.0), m.max_velocity_mm_s),
                ("ACCEL", Some(0.0), m.max_accel_mm_s2),
                ("ACCEL_TO_DECEL", Some(0.0), m.max_accel_mm_s2),
                ("SQUARE_CORNER_VELOCITY", Some(0.0), None),
                ("MINIMUM_CRUISE_RATIO", Some(0.0), Some(1.0)),
            ],
        ),
        "SET_GCODE_OFFSET" => {
            if params.is_empty() {
                return Err(refused(name, "only Z= is allowed"));
            }
            check_numbers(
                name,
                params,
                &[(
                    "Z",
                    Some(-MAX_GCODE_OFFSET_Z_MM),
                    Some(MAX_GCODE_OFFSET_Z_MM),
                )],
            )
        }
        "BED_MESH_PROFILE" => {
            if params.is_empty() || params.iter().any(|(k, _)| k != "LOAD") {
                return Err(refused(name, "only LOAD= is allowed"));
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Is `value` a name, not a number Python's `float` (or a template's
/// `|float`) would read: letters, digits and `_`, starting with a letter or
/// `_`, and not `inf`, `nan` or `infinity`.
fn is_name(value: &str) -> bool {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !["INF", "NAN", "INFINITY"].contains(&value.to_ascii_uppercase().as_str())
}

/// A command the person allowed by name: its temperature-like parameters
/// are still checked (ADR-0050 point 4; a `TARGET` by ADR-0053).
fn check_macro(
    name: &str,
    params: &[(String, String)],
    policy: &ScanPolicy,
) -> Result<(), Violation> {
    if name == "PID_CALIBRATE" {
        check_heater_command(name, params, "HEATER", &["TARGET"], policy)?;
    }
    for (key, value) in params {
        let mut heaters = Vec::new();
        if key.contains("CHAMBER") {
            heaters.push(Heater::Chamber);
        }
        if key.contains("BED") {
            heaters.push(Heater::Bed);
        }
        if ["TEMP", "EXTRUDER", "HOTEND", "NOZZLE"]
            .iter()
            .any(|w| key.contains(w))
        {
            heaters.push(Heater::Nozzle);
        }
        // A bare target (`TARGET`, `MY_TARGET`) is the heater its `HEATER=`
        // names, or the nozzle when it names none (ADR-0053).
        if heaters.is_empty() && key.contains("TARGET") {
            heaters.extend(values(params, "HEATER").map(heater_of));
            if heaters.is_empty() {
                heaters.push(Heater::Nozzle);
            }
        }
        if heaters.is_empty() || is_name(value) {
            continue;
        }
        let v = temperature(name, key, value)?;
        for heater in heaters {
            check_heat(name, heater, v, policy)?;
        }
    }
    Ok(())
}

/// Check an extended command (ADR-0050).
pub(crate) fn check(
    name: &str,
    params: &[(String, String)],
    policy: &ScanPolicy,
) -> Result<(), Violation> {
    if NEVER_ALLOWED.contains(&name) {
        return Err(refused(name, "it is never allowed"));
    }
    match name {
        "SET_HEATER_TEMPERATURE" => {
            return check_heater_command(name, params, "HEATER", &["TARGET"], policy);
        }
        "TEMPERATURE_WAIT" => {
            return check_heater_command(name, params, "SENSOR", &["MINIMUM", "MAXIMUM"], policy);
        }
        _ => {}
    }
    debug_assert!(!HEATER_COMMANDS.contains(&name));
    if ALLOWED.contains(&name) {
        return check_allowed(name, params, policy);
    }
    if policy.allowed_macros.iter().any(|m| m == name) {
        return check_macro(name, params, policy);
    }
    Err(refused(
        name,
        "it is not on the gate's list, and the person has not allowed it for this printer",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(line: &str) -> Vec<(String, String)> {
        match read(line.as_bytes()) {
            Line::Extended { params, .. } => params,
            other => panic!("{line:?}: {other:?}"),
        }
    }

    fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn reads_like_klipper() {
        for traditional in [
            "",
            "   ",
            "G28",
            "M104 S200",
            "g1 x10",
            "N5 G1 X1*33",
            "T0",
            "*",
            "5SET_HEATER_TEMPERATURE",
        ] {
            assert_eq!(
                read(traditional.as_bytes()),
                Line::Traditional,
                "{traditional:?}"
            );
        }
        assert_eq!(
            read(b"N7 set_fan_speed fan=x speed=1"),
            Line::Extended {
                name: "SET_FAN_SPEED".into(),
                params: pairs(&[("FAN", "x"), ("SPEED", "1")]),
            }
        );
        assert!(matches!(read(b"M_X"), Line::Extended { .. }));
        assert_eq!(
            params(r#"RESPOND MSG="a \"b\" c" PREFIX='x y' K=a\ b E="" #rest"#),
            pairs(&[
                ("MSG", "a \"b\" c"),
                ("PREFIX", "x y"),
                ("K", "a b"),
                ("E", "")
            ])
        );
        assert_eq!(params("FOO A=1=2 *B=3"), pairs(&[("A", "1=2")]));
        for unreadable in [
            "MACRO2B",
            "FOO A",
            "FOO A=\"1",
            "FOO A=1\\",
            "n1 FOO",
            "FOO=1",
        ] {
            assert!(
                matches!(read(unreadable.as_bytes()), Line::Unreadable { .. }),
                "{unreadable:?}"
            );
        }
    }

    #[test]
    fn names_and_heaters() {
        assert!(is_name("extruder1") && is_name("_x") && is_name("PLA"));
        for not_name in ["inf", "NaN", "Infinity", "1", "-inf", "", "a-b", "2e2"] {
            assert!(!is_name(not_name), "{not_name}");
        }
        assert_eq!(heater_of("extruder"), Heater::Nozzle);
        assert_eq!(heater_of("Extruder12"), Heater::Nozzle);
        assert_eq!(heater_of("heater_bed"), Heater::Bed);
        assert_eq!(heater_of("extruder_stepper"), Heater::Chamber);
        assert_eq!(heater_of("heater_generic chamber"), Heater::Chamber);
    }
}
