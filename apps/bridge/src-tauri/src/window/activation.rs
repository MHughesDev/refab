//! The press behind a human-only command (`desktop-app.md`, "How the
//! window reaches the server"). The window passes, with every command that
//! acts, the user activation of the click or key press on that control: the
//! event's `isTrusted`, when it happened and a one-time nonce. The Rust side
//! refuses a call without one, with an untrusted one, with one older than
//! [`ACTIVATION_LIFETIME_MS`] or with a nonce it has seen before
//! (`not_user_activated`, logged). A press is used by one command only.
//!
//! This is the window's own check, in front of the server's and the
//! bridge's (safety-policy.md): those still decide every rule.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::commands::UiError;

/// How long a press is good for, as on the phone (safety-policy.md,
/// "Human-only actions": a one-shot activation valid for 2 seconds).
pub const ACTIVATION_LIFETIME_MS: u64 = 2_000;

/// How far ahead of this clock a press may claim to be (the web view and
/// this process read the same clock; this only absorbs rounding).
const FUTURE_SLACK_MS: u64 = 1_000;

/// How many used nonces are remembered.
const SEEN: usize = 256;

/// The user activation the window sends with a command that acts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Activation {
    /// The event's `isTrusted`: a real click or key press, not a script's.
    pub trusted: bool,
    /// When the press happened, Unix milliseconds.
    pub at_ms: u64,
    /// One time only: 16–64 characters of `[A-Za-z0-9_-]`.
    pub nonce: String,
}

/// Why a press was refused (logged; the window gets `not_user_activated`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// No activation came with the command.
    Missing,
    /// The event was not a person's (`isTrusted` false).
    Untrusted,
    /// Older than [`ACTIVATION_LIFETIME_MS`], or from the future.
    Stale,
    /// The nonce is malformed or was used before.
    Reused,
}

impl Refusal {
    fn as_str(self) -> &'static str {
        match self {
            Refusal::Missing => "missing",
            Refusal::Untrusted => "untrusted",
            Refusal::Stale => "stale",
            Refusal::Reused => "reused",
        }
    }
}

fn system_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Checks presses and remembers the nonces used.
pub struct ActivationGuard {
    seen: Mutex<VecDeque<String>>,
    now_ms: Box<dyn Fn() -> u64 + Send + Sync>,
}

impl std::fmt::Debug for ActivationGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActivationGuard").finish_non_exhaustive()
    }
}

impl Default for ActivationGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl ActivationGuard {
    /// A guard on the system clock.
    pub fn new() -> Self {
        Self::with_clock(system_ms)
    }

    /// A guard on another clock (tests).
    pub fn with_clock(now_ms: impl Fn() -> u64 + Send + Sync + 'static) -> Self {
        ActivationGuard {
            seen: Mutex::new(VecDeque::with_capacity(SEEN)),
            now_ms: Box::new(now_ms),
        }
    }

    fn judge(&self, activation: Option<&Activation>) -> Result<(), Refusal> {
        let a = activation.ok_or(Refusal::Missing)?;
        if !a.trusted {
            return Err(Refusal::Untrusted);
        }
        let now = (self.now_ms)();
        if a.at_ms > now.saturating_add(FUTURE_SLACK_MS)
            || now.saturating_sub(a.at_ms) > ACTIVATION_LIFETIME_MS
        {
            return Err(Refusal::Stale);
        }
        let well_formed = (16..=64).contains(&a.nonce.len())
            && a.nonce
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
        if !well_formed {
            return Err(Refusal::Reused);
        }
        let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        if seen.iter().any(|n| *n == a.nonce) {
            return Err(Refusal::Reused);
        }
        if seen.len() == SEEN {
            seen.pop_front();
        }
        seen.push_back(a.nonce.clone());
        Ok(())
    }

    /// Accept `activation` for `command`, once; otherwise refuse with
    /// `not_user_activated` and log the refusal (never a secret: the
    /// command's name and why).
    pub fn require(&self, command: &str, activation: Option<&Activation>) -> Result<(), UiError> {
        self.judge(activation).map_err(|why| {
            tracing::warn!(
                command,
                reason = why.as_str(),
                "not_user_activated: a command that acts came without a press"
            );
            UiError {
                code: "not_user_activated".into(),
                message: "This needs a click on its own button.".into(),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    fn press(at_ms: u64, nonce: &str) -> Activation {
        Activation {
            trusted: true,
            at_ms,
            nonce: nonce.into(),
        }
    }

    fn guard(now: &Arc<AtomicU64>) -> ActivationGuard {
        let clock = now.clone();
        ActivationGuard::with_clock(move || clock.load(Ordering::SeqCst))
    }

    #[test]
    fn a_fresh_trusted_press_works_once() {
        let now = Arc::new(AtomicU64::new(1_000_000));
        let g = guard(&now);
        let a = press(999_500, "n0nce-aaaaaaaaaaaa");
        assert!(g.require("stop_printer", Some(&a)).is_ok());
        let again = g.require("stop_printer", Some(&a)).unwrap_err();
        assert_eq!(again.code, "not_user_activated");
    }

    #[test]
    fn missing_untrusted_stale_and_malformed_presses_are_refused() {
        let now = Arc::new(AtomicU64::new(1_000_000));
        let g = guard(&now);
        assert_eq!(g.judge(None), Err(Refusal::Missing));
        let mut a = press(1_000_000, "untrusted-aaaaaaaa");
        a.trusted = false;
        assert_eq!(g.judge(Some(&a)), Err(Refusal::Untrusted));
        assert_eq!(
            g.judge(Some(&press(1_000_000 - 2_001, "stale-aaaaaaaaaaaa"))),
            Err(Refusal::Stale)
        );
        assert_eq!(
            g.judge(Some(&press(1_000_000 + 5_000, "future-aaaaaaaaaaa"))),
            Err(Refusal::Stale)
        );
        assert_eq!(
            g.judge(Some(&press(1_000_000, "short"))),
            Err(Refusal::Reused)
        );
        assert_eq!(
            g.judge(Some(&press(1_000_000, "has spaces in it ok"))),
            Err(Refusal::Reused)
        );
        // At the edge of its life it still counts.
        assert!(
            g.judge(Some(&press(1_000_000 - 2_000, "edge-aaaaaaaaaaaaa")))
                .is_ok()
        );
    }

    #[test]
    fn unknown_fields_do_not_parse() {
        let bad = serde_json::json!({"trusted": true, "at_ms": 1, "nonce": "x", "agent": true});
        assert!(serde_json::from_value::<Activation>(bad).is_err());
    }
}
