//! Line numbers and checksums (architecture part `marlin-framing`).
//!
//! Every line the host sends is framed as `N<line> <gcode>*<checksum>`, where
//! the checksum is the XOR of every byte before the `*` (spec:
//! printer-driver-interface › Drivers; research › USB (Marlin)). The printer
//! checks both and asks for the line again (`Resend:`) when either is wrong.

/// Longest G-code text (comment stripped) the driver frames. Marlin's
/// command buffer holds 96 bytes per line including `N<line> ` and
/// `*<checksum>`; a longer line would be cut off and fail its checksum on
/// every resend.
pub const MAX_GCODE_LEN: usize = 80;

/// XOR of every byte of `text`.
pub fn checksum(text: &str) -> u8 {
    text.bytes().fold(0, |acc, b| acc ^ b)
}

/// `N<number> <gcode>*<checksum>`, without the line ending.
pub fn frame(number: u32, gcode: &str) -> String {
    let body = format!("N{number} {gcode}");
    let cs = checksum(&body);
    format!("{body}*{cs}")
}

/// The G-code on one line of a file: the comment (from `;`) removed and
/// whitespace trimmed. `None` for a blank or comment-only line.
pub fn strip_comment(raw: &str) -> Option<&str> {
    let code = raw.split(';').next().unwrap_or("").trim();
    (!code.is_empty()).then_some(code)
}

/// Why a G-code line cannot be framed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LineProblem {
    /// Longer than [`MAX_GCODE_LEN`].
    TooLong(usize),
    /// Contains `*` (would be read as the checksum) or a control character.
    BadCharacter(char),
}

impl std::fmt::Display for LineProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LineProblem::TooLong(n) => write!(
                f,
                "line is {n} characters long; Marlin accepts at most {MAX_GCODE_LEN}"
            ),
            LineProblem::BadCharacter(c) => write!(f, "line contains {c:?}"),
        }
    }
}

/// Checks that one G-code line (comment already stripped) can be framed.
pub fn check_line(gcode: &str) -> Result<(), LineProblem> {
    if let Some(c) = gcode.chars().find(|c| *c == '*' || c.is_control()) {
        return Err(LineProblem::BadCharacter(c));
    }
    if gcode.len() > MAX_GCODE_LEN {
        return Err(LineProblem::TooLong(gcode.len()));
    }
    Ok(())
}

/// The command word of a G-code line, upper-cased (`G1`, `M104`, `T0`).
/// Leading zeros are dropped (`G01` is `G1`).
pub fn command_word(gcode: &str) -> Option<String> {
    let word = gcode.split_whitespace().next()?;
    let mut chars = word.chars();
    let letter = chars.next()?.to_ascii_uppercase();
    if !letter.is_ascii_alphabetic() {
        return None;
    }
    let digits: String = chars.take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return Some(letter.to_string());
    }
    let number: u32 = digits.parse().ok()?;
    Some(format!("{letter}{number}"))
}

/// The value of parameter `letter` in a G-code line (`S` in `M104 S200`).
pub fn param(gcode: &str, letter: char) -> Option<f32> {
    gcode.split_whitespace().skip(1).find_map(|w| {
        let mut chars = w.chars();
        let first = chars.next()?;
        if first.eq_ignore_ascii_case(&letter) {
            chars.as_str().parse().ok()
        } else {
            None
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Known framed lines. The checksums were worked out independently (XOR
    /// of the bytes, by hand and with a one-line script), not taken from any
    /// host's code; `N0 M110 N0*125` is the line every Marlin host guide
    /// shows for resetting the line number.
    #[test]
    fn checksum_vectors() {
        let vectors: &[(u32, &str, u8, &str)] = &[
            (0, "M110 N0", 125, "N0 M110 N0*125"),
            (1, "M115", 39, "N1 M115*39"),
            (1, "M105", 38, "N1 M105*38"),
            (2, "M155 S2", 97, "N2 M155 S2*97"),
            (1, "G28", 18, "N1 G28*18"),
            (3, "T0", 57, "N3 T0*57"),
            (
                123,
                "G1 X10.000 Y20.000 F3000",
                79,
                "N123 G1 X10.000 Y20.000 F3000*79",
            ),
        ];
        for &(n, gcode, cs, framed) in vectors {
            assert_eq!(checksum(&format!("N{n} {gcode}")), cs, "{gcode}");
            assert_eq!(frame(n, gcode), framed);
        }
        assert_eq!(checksum(""), 0);
        // XOR is its own inverse: a byte repeated twice cancels out.
        assert_eq!(checksum("GG"), 0);
    }

    #[test]
    fn strip_comment_and_blank_lines() {
        assert_eq!(strip_comment("G1 X1 ; move"), Some("G1 X1"));
        assert_eq!(strip_comment("  M104 S200  "), Some("M104 S200"));
        assert_eq!(strip_comment(";LAYER:3"), None);
        assert_eq!(strip_comment("   "), None);
        assert_eq!(strip_comment(""), None);
    }

    #[test]
    fn check_line_rejects_star_control_and_long_lines() {
        assert!(check_line("G1 X1 Y2 F3000").is_ok());
        assert_eq!(check_line("M117 a*b"), Err(LineProblem::BadCharacter('*')));
        assert_eq!(
            check_line("M117 a\tb"),
            Err(LineProblem::BadCharacter('\t'))
        );
        let long = format!("M117 {}", "x".repeat(MAX_GCODE_LEN));
        assert!(matches!(check_line(&long), Err(LineProblem::TooLong(_))));
    }

    #[test]
    fn command_words_and_params() {
        assert_eq!(command_word("G1 X1").as_deref(), Some("G1"));
        assert_eq!(command_word("g01 x1").as_deref(), Some("G1"));
        assert_eq!(command_word("M104 S200 T1").as_deref(), Some("M104"));
        assert_eq!(command_word("T0").as_deref(), Some("T0"));
        assert_eq!(command_word("").as_deref(), None);
        assert_eq!(param("M104 S200 T1", 'S'), Some(200.0));
        assert_eq!(param("M104 S200 T1", 't'), Some(1.0));
        assert_eq!(param("M104 T1", 'S'), None);
        assert_eq!(param("M140 S", 'S'), None);
    }
}
