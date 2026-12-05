//! The scan engine wanted on first need (W-11, ADR-0060 item 3;
//! `desktop-app.md`, "Automatic upkeep"): `create_design` with
//! `source: photos` or `capture/finish` without an engine pack marks it
//! **wanted**; the tray sees that in `GET /v1/compute` (`engine`), downloads
//! the pack by itself (the same checked download as P1-26) and reports its
//! progress with `PUT /v1/compute/engine/progress`, which whoever asked sees
//! in the refusal's words and the `ComputeTierCard`. The end (`done` or
//! `failed`) clears `wanted`, so a failed download waits for the next need.
//! Reading the compute status never wants it.

use serde::{Deserialize, Serialize};

/// The download's progress, as the tray reports it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Adding {
    /// `downloading`, `checking` or `moving`.
    pub step: String,
    /// Bytes done (of the download).
    pub done: u64,
    /// Bytes in all; `0` when not known.
    pub total: u64,
}

/// What `GET /v1/compute` shows beside the status.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct EngineNeed {
    /// A scan or a design from photos needed the engine since the last
    /// download ended.
    pub wanted: bool,
    /// The download, while the tray runs it.
    pub adding: Option<Adding>,
}

/// `PUT /v1/compute/engine/progress`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Progress {
    /// `downloading`, `checking`, `moving`, `done` or `failed`.
    pub step: String,
    /// Bytes done.
    #[serde(default)]
    pub done: u64,
    /// Bytes in all.
    #[serde(default)]
    pub total: u64,
    /// Why it failed (`failed` only), for the log.
    #[serde(default)]
    pub message: Option<String>,
}

/// A step the route does not know.
#[derive(Debug, PartialEq, Eq)]
pub struct BadStep;

impl EngineNeed {
    /// Apply the tray's report.
    pub fn report(&mut self, p: &Progress) -> Result<(), BadStep> {
        match p.step.as_str() {
            "downloading" | "checking" | "moving" => {
                self.adding = Some(Adding {
                    step: p.step.clone(),
                    done: p.done,
                    total: p.total,
                });
            }
            "done" | "failed" => {
                self.wanted = false;
                self.adding = None;
            }
            _ => return Err(BadStep),
        }
        Ok(())
    }
}

/// `312 MB` or `1.4 GB` (decimal units, as the size in Settings).
pub fn size_words(bytes: u64) -> String {
    const MB: f64 = 1_000_000.0;
    const GB: f64 = 1_000_000_000.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else {
        format!("{} MB", (b / MB).round() as u64)
    }
}

/// The words of the `engine_missing` refusal (`desktop-app.md`, "Automatic
/// upkeep"), with the download's progress when it is known.
pub fn missing_words(adding: Option<&Adding>) -> String {
    let mut words = "Refab is adding the scan engine now (a one-time download). Try again in a few minutes, or design from measurements or a model file.".to_owned();
    if let Some(a) = adding.filter(|a| a.step == "downloading" && a.total > 0) {
        words.push_str(&format!(
            " … downloading: {} of {}.",
            size_words(a.done),
            size_words(a.total)
        ));
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(step: &str, done: u64, total: u64) -> Progress {
        Progress {
            step: step.into(),
            done,
            total,
            message: None,
        }
    }

    #[test]
    fn progress_steps_and_words() {
        let mut n = EngineNeed {
            wanted: true,
            adding: None,
        };
        assert!(missing_words(None).starts_with("Refab is adding the scan engine now"));
        n.report(&p("downloading", 312_000_000, 1_400_000_000))
            .unwrap();
        assert!(
            missing_words(n.adding.as_ref()).ends_with(" … downloading: 312 MB of 1.4 GB."),
            "{}",
            missing_words(n.adding.as_ref())
        );
        assert_eq!(n.report(&p("installing", 0, 0)), Err(BadStep));
        n.report(&p("failed", 0, 0)).unwrap();
        assert_eq!(n, EngineNeed::default(), "the end clears wanted");
    }
}
