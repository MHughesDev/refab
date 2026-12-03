//! The task that watches OctoPrint for one session: push socket messages,
//! polling as the fallback (and whenever the socket is quiet), and the host
//! going away. It only reads: it never sends a command, so nothing is ever
//! replayed (CLAUDE.md rule 2).

use std::sync::Arc;

use refab_driver::{ClockExt, Message, MessageConnection, SharedClock};
use tokio::time::Instant;

use crate::api::Push;
use crate::caps::{firmware_from_event, parse_m115};
use crate::client::Client;
use crate::config::OctoPrintConfig;
use crate::driver::{Shared, is_unreachable, poll_snapshot};
use crate::state::Snapshot;

pub(crate) struct Monitor {
    client: Client,
    shared: Arc<Shared>,
    clock: SharedClock,
    config: OctoPrintConfig,
    push: Option<MessageConnection>,
    failures: u32,
}

enum Wake {
    Push(Option<Message>),
    Tick,
}

impl Monitor {
    pub fn new(
        client: Client,
        shared: Arc<Shared>,
        clock: SharedClock,
        config: OctoPrintConfig,
        push: Option<MessageConnection>,
    ) -> Self {
        Monitor {
            client,
            shared,
            clock,
            config,
            push,
            failures: 0,
        }
    }

    pub async fn run(mut self) {
        let mut last_push = self.clock.now();
        let mut next_poll = self.clock.now() + self.config.poll_interval;
        loop {
            let sleep = self.clock.sleep_until(next_poll);
            let wake = match self.push.as_mut() {
                Some(push) => {
                    let mut gone = push.disconnected.clone();
                    tokio::select! {
                        biased;
                        m = push.incoming.recv() => Wake::Push(m),
                        () = gone.wait() => Wake::Push(None),
                        () = sleep => Wake::Tick,
                    }
                }
                None => {
                    sleep.await;
                    Wake::Tick
                }
            };
            let now = self.clock.now();
            match wake {
                Wake::Push(Some(msg)) => {
                    last_push = now;
                    if !self.on_push(msg, now) {
                        self.drop_push("OctoPrint asked to authenticate again");
                    }
                }
                Wake::Push(None) => {
                    self.drop_push("the push socket closed");
                    if !self.poll().await {
                        return;
                    }
                    next_poll = self.clock.now() + self.config.poll_interval;
                }
                Wake::Tick => {
                    let quiet = now.duration_since(last_push) >= self.config.push_silence;
                    if (self.push.is_none() || quiet) && !self.poll().await {
                        return;
                    }
                    next_poll = self.clock.now() + self.config.poll_interval;
                }
            }
        }
    }

    fn drop_push(&mut self, why: &str) {
        if self.push.take().is_some() {
            tracing::debug!(why, "octoprint: push socket gone; polling instead");
            self.shared.update(|i| {
                i.push_active = false;
                Vec::new()
            });
        }
    }

    /// Handles one push message. `false` if the socket is no longer usable.
    fn on_push(&mut self, msg: Message, now: Instant) -> bool {
        let Message::Text(text) = msg else {
            return true;
        };
        match Push::parse(&text) {
            Some(Push::Current(c)) => {
                for line in &c.logs {
                    if let Some(fw) = parse_m115(line) {
                        self.shared.set_firmware(fw);
                    }
                }
                let readings = c.temps.last().cloned().unwrap_or_default();
                let snap = Snapshot::new(&c.state, &readings, &c.job, &c.progress);
                self.shared.update(|i| i.tracker.observe(&snap, now));
            }
            Some(Push::Event(e)) => {
                if e.kind.as_deref() == Some("FirmwareData")
                    && let Some(fw) = firmware_from_event(&e.payload)
                {
                    self.shared.set_firmware(fw);
                }
                self.shared.update(|i| {
                    i.tracker.on_event(&e);
                    Vec::new()
                });
            }
            Some(Push::ReauthRequired) => return false,
            Some(Push::Connected | Push::Other) | None => {}
        }
        true
    }

    /// Polls once. `false` if the host is lost (the session is over).
    async fn poll(&mut self) -> bool {
        match poll_snapshot(&self.client).await {
            Ok(snap) => {
                self.failures = 0;
                let now = self.clock.now();
                self.shared.update(|i| i.tracker.observe(&snap, now));
                true
            }
            Err(e) if is_unreachable(&e) => {
                self.shared.lost(&e.to_string());
                false
            }
            Err(e) => {
                self.failures += 1;
                tracing::debug!(error = %e, failures = self.failures, "octoprint: poll failed");
                if self.failures >= self.config.max_poll_failures {
                    self.shared.lost(&e.to_string());
                    return false;
                }
                // Try again soon, not at once.
                self.clock
                    .sleep(
                        self.config
                            .poll_interval
                            .min(std::time::Duration::from_secs(1)),
                    )
                    .await;
                true
            }
        }
    }
}
