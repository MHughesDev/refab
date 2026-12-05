//! What closing the window and quitting Refab do (`desktop-app.md`,
//! "Running in the background"; ADR-0035).
//!
//! - Closing the window hides it; the server, the bridge and the workers
//!   keep running. With `keep_running_when_closed` off, closing asks
//!   `Quit Refab?` first, except while a printer is active: then it hides
//!   and says why in a Windows notification.
//! - `Quit Refab` while a printer is active asks first, naming the
//!   printers: the print goes on (the printer runs its file), but nothing
//!   watches it or can stop it from Refab until the app is back.
//!
//! The decisions are here, over [`WindowControl`], so they are tested on
//! every platform; the Tauri shell implements the trait.

use refab_bridge_core::protocol::events::{
    PrinterSnapshot, PrinterState, StateSnapshot, TempReading,
};
use serde::Serialize;

/// The question the window shows before Refab quits.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct QuitQuestion {
    /// The active printers, by name; empty when none is.
    pub printers: Vec<String>,
    /// `Quit Refab?`
    pub title: String,
    /// One line on what quitting means.
    pub body: String,
}

/// Build the question for these active printers.
pub fn quit_question(active: &[String]) -> QuitQuestion {
    let body = match active {
        [] => "Your printers stop being watched until you open Refab again.".to_owned(),
        [one] => format!(
            "{one} is active. The print goes on, but nothing watches it or can stop it from Refab until you open Refab again."
        ),
        many => format!(
            "{} are active. Their prints go on, but nothing watches them or can stop them from Refab until you open Refab again.",
            join_names(many)
        ),
    };
    QuitQuestion {
        printers: active.to_vec(),
        title: "Quit Refab?".into(),
        body,
    }
}

fn join_names(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// What the shell can do with the window.
pub trait WindowControl {
    /// Hide the window (the app stays in the tray).
    fn hide(&self);
    /// Show the window and ask the question; the person answers there.
    fn ask_to_quit(&self, question: &QuitQuestion);
    /// A Windows notification.
    fn notify(&self, title: &str, body: &str);
    /// Stop the server and the bridge, then exit.
    fn quit(&self);
}

/// What a close did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Closed {
    /// Hidden; everything keeps running.
    Hidden,
    /// Hidden, with a notification saying why (a printer is active).
    HiddenWhileActive,
    /// The quit question is showing.
    Asked,
}

/// The window's close button. It never quits by itself.
pub fn on_close(
    w: &impl WindowControl,
    keep_running_when_closed: bool,
    active: &[String],
) -> Closed {
    if keep_running_when_closed {
        w.hide();
        return Closed::Hidden;
    }
    if !active.is_empty() {
        w.hide();
        w.notify(
            "Refab is still running",
            &format!(
                "{} active, so Refab stays in the tray and keeps watching. Quit from the tray when printing is done.",
                if active.len() == 1 {
                    format!("{} is", active[0])
                } else {
                    format!("{} are", join_names(active))
                }
            ),
        );
        return Closed::HiddenWhileActive;
    }
    w.ask_to_quit(&quit_question(active));
    Closed::Asked
}

/// What `Quit Refab` in the tray menu did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuitAsked {
    /// Nothing active: Refab quit.
    Quit,
    /// A printer is active: the question is showing.
    Asked,
}

/// `Quit Refab` in the tray menu: quits at once when nothing is active,
/// otherwise asks, naming the printers.
pub fn on_quit(w: &impl WindowControl, active: &[String]) -> QuitAsked {
    if active.is_empty() {
        w.quit();
        QuitAsked::Quit
    } else {
        w.ask_to_quit(&quit_question(active));
        QuitAsked::Asked
    }
}

fn heating(temps: &[TempReading]) -> bool {
    temps.iter().any(|t| t.target_c.is_some_and(|c| c > 0.0))
}

/// Whether a printer is active (`app-ui.md`, "Stop and the kill switch"):
/// printing, paused, preparing or finishing, a job on it, or a heater with
/// a target above 0.
pub fn is_active(p: &PrinterSnapshot) -> bool {
    p.job_id.is_some()
        || matches!(
            p.state,
            PrinterState::Printing
                | PrinterState::Paused { .. }
                | PrinterState::Preparing
                | PrinterState::Finishing
        )
        || p.telemetry.as_ref().is_some_and(|t| heating(&t.temps))
}

/// The active printers of a snapshot, by name (`names` maps a printer ID to
/// its name; an unknown one is `a printer`).
pub fn active_names(
    snapshot: &StateSnapshot,
    names: &dyn Fn(&str) -> Option<String>,
) -> Vec<String> {
    snapshot
        .printers
        .iter()
        .filter(|p| is_active(p))
        .map(|p| names(p.printer_id.as_str()).unwrap_or_else(|| "A printer".to_owned()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_question_names_the_printers() {
        assert_eq!(
            quit_question(&["Ender 3".into()]).body,
            "Ender 3 is active. The print goes on, but nothing watches it or can stop it from Refab until you open Refab again."
        );
        assert!(
            quit_question(&["A".into(), "B".into(), "C".into()])
                .body
                .starts_with("A, B and C are active.")
        );
        assert_eq!(quit_question(&[]).title, "Quit Refab?");
    }
}
