//! Host action commands (architecture part `marlin-actions`).
//!
//! Marlin built with host action commands tells the host what happened on
//! the printer with `//action:<name> [detail]` lines: `pause`/`paused` when
//! its screen, a `M600`-style filament change or a runout sensor stops the
//! print, `resume`/`resumed`, `cancel`, and prompt and notification lines.
//! The exact wording of the runout lines differs between builds, so runout is
//! recognised by keyword (`runout`, `out_of_filament`, `filament`) rather than
//! by one fixed string.
//!
//! What the driver does with each (see `conn.rs`):
//! - runout: `FilamentRunout`, then `State(Paused)` (a fault pause);
//! - any other pause: `PrinterError { code: "printer_paused" }`, then
//!   `State(Paused)`. The cause is unknown to the host, so it is treated as a
//!   fault and resuming needs a person (safety policy, gate rule 8);
//! - resume: logged only. The driver never resumes on its own; resuming is
//!   the bridge core's call through `resume()`;
//! - cancel: the job stops (`JobFailed`, then `State(Idle)`);
//! - everything else: `Log`.

/// What a `//action:` line asks of the host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostAction {
    /// Filament ran out (a pause or prompt naming runout or filament).
    Runout { detail: String },
    /// The printer paused, or asks the host to pause, for another reason.
    Pause { detail: String },
    /// The printer asks the host to resume (or says it resumed).
    Resume,
    /// The printer asks the host to cancel the job.
    Cancel,
    /// Prompts, notifications and anything else: for the log.
    Other(String),
}

/// The prefix of a host action line.
pub const PREFIX: &str = "//action:";

impl HostAction {
    /// Parses the text after `//action:`.
    pub fn parse(rest: &str) -> HostAction {
        let rest = rest.trim();
        let lower = rest.to_ascii_lowercase();
        let name = lower
            .split(|c: char| c.is_whitespace() || c == ':')
            .next()
            .unwrap_or("");
        let detail = rest[name.len().min(rest.len())..]
            .trim_start_matches([':', ' '])
            .to_owned();
        let runout = lower.contains("runout")
            || lower.contains("out_of_filament")
            || lower.contains("filament");
        match name {
            "out_of_filament" => HostAction::Runout {
                detail: rest.to_owned(),
            },
            "pause" | "paused" if runout => HostAction::Runout {
                detail: rest.to_owned(),
            },
            "prompt_begin" if lower.contains("runout") => HostAction::Runout {
                detail: rest.to_owned(),
            },
            "pause" | "paused" => HostAction::Pause { detail },
            "resume" | "resumed" => HostAction::Resume,
            "cancel" => HostAction::Cancel,
            _ => HostAction::Other(rest.to_owned()),
        }
    }

    /// Parses a whole line; `None` unless it starts with `//action:`.
    pub fn from_line(line: &str) -> Option<HostAction> {
        line.trim().strip_prefix(PREFIX).map(HostAction::parse)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pause_resume_cancel() {
        assert_eq!(
            HostAction::from_line("//action:pause"),
            Some(HostAction::Pause {
                detail: String::new()
            })
        );
        assert_eq!(
            HostAction::from_line("//action:paused"),
            Some(HostAction::Pause {
                detail: String::new()
            })
        );
        assert_eq!(
            HostAction::from_line("//action:resume"),
            Some(HostAction::Resume)
        );
        assert_eq!(
            HostAction::from_line("//action:resumed"),
            Some(HostAction::Resume)
        );
        assert_eq!(
            HostAction::from_line("//action:cancel"),
            Some(HostAction::Cancel)
        );
        assert_eq!(HostAction::from_line("echo:pause"), None);
    }

    #[test]
    fn runout_is_recognised_by_keyword() {
        for line in [
            "//action:out_of_filament T0",
            "//action:pause filament_runout",
            "//action:paused filament_runout T0",
            "//action:prompt_begin FilamentRunout T0",
        ] {
            assert!(
                matches!(HostAction::from_line(line), Some(HostAction::Runout { .. })),
                "{line}"
            );
        }
    }

    #[test]
    fn prompts_and_notifications_are_other() {
        assert_eq!(
            HostAction::from_line("//action:notification Printing..."),
            Some(HostAction::Other("notification Printing...".into()))
        );
        assert!(matches!(
            HostAction::from_line("//action:prompt_begin Nozzle Parked"),
            Some(HostAction::Other(_))
        ));
    }
}
