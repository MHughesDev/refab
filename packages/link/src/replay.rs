//! Nonces seen recently, so a knock is used once.

use std::collections::{HashSet, VecDeque};

use crate::REPLAY_WINDOW_S;

/// The nonces of accepted knocks of the last [`REPLAY_WINDOW_S`] seconds
/// (or another window), at most `capacity` of them. Only knocks whose MAC
/// checked are recorded, so the window grows only with a paired phone's
/// own knocks. When it is full of unexpired nonces, new knocks are refused
/// (fail closed) until some expire.
///
/// A nonce first seen at `t` is remembered through `t + window` inclusive.
/// A datagram knock is accepted while `|now - at| <= 60`, 121 whole seconds
/// from the first to the last; first accepted at `t >= at - 60`, it is
/// still remembered at `at + 60`, its last second.
#[derive(Debug)]
pub struct ReplayWindow {
    order: VecDeque<(u64, [u8; 16])>,
    seen: HashSet<[u8; 16]>,
    capacity: usize,
    window: u64,
}

impl Default for ReplayWindow {
    fn default() -> Self {
        Self::new(4096)
    }
}

impl ReplayWindow {
    /// A window holding at most `capacity` nonces for [`REPLAY_WINDOW_S`].
    pub fn new(capacity: usize) -> Self {
        Self::with_window(capacity, REPLAY_WINDOW_S)
    }

    /// A window holding at most `capacity` nonces for `window_s` seconds:
    /// at least the span in which the thing they name can be accepted.
    pub fn with_window(capacity: usize, window_s: u64) -> Self {
        ReplayWindow {
            order: VecDeque::new(),
            seen: HashSet::new(),
            capacity,
            window: window_s,
        }
    }

    fn prune(&mut self, now: u64) {
        while let Some(&(at, nonce)) = self.order.front() {
            if now.saturating_sub(at) <= self.window {
                break;
            }
            self.order.pop_front();
            self.seen.remove(&nonce);
        }
    }

    /// Record `nonce` seen at `now`. True if it is fresh; false if it was
    /// seen in the window or the window is full.
    pub fn check(&mut self, nonce: [u8; 16], now: u64) -> bool {
        self.prune(now);
        if self.seen.contains(&nonce) || self.order.len() >= self.capacity {
            return false;
        }
        self.seen.insert(nonce);
        self.order.push_back((now, nonce));
        true
    }

    /// How many nonces are remembered.
    pub fn len(&self) -> usize {
        self.order.len()
    }

    /// No nonce is remembered.
    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }
}
