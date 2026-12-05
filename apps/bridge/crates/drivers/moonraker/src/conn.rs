//! The state shared by the driver and its connection task, and the task
//! itself: it owns the WebSocket's incoming side, merges status updates,
//! feeds the [`Tracker`] and emits its events.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use refab_driver::{ClockExt, DisconnectSignal, Message, PrinterEvent, PrinterState, SharedClock};
use serde_json::Value;
use tokio::sync::{broadcast, mpsc, oneshot};

use crate::caps::HeaterNames;
use crate::rpc::{self, Incoming};
use crate::state::Tracker;
use crate::status::StatusStore;

/// Longest `Log` line passed on (printer output).
const MAX_LOG_LINE: usize = 500;

/// Everything behind the lock.
#[derive(Debug, Default)]
pub(crate) struct Inner {
    pub tracker: Tracker,
    pub store: StatusStore,
    pub heaters: HeaterNames,
    /// The connection task is running.
    pub live: bool,
}

#[derive(Debug)]
pub(crate) struct Shared {
    inner: Mutex<Inner>,
    pub(crate) events: broadcast::Sender<PrinterEvent>,
    next_id: AtomicU64,
}

impl Shared {
    pub(crate) fn new(capacity: usize) -> Self {
        let (events, _) = broadcast::channel(capacity);
        Shared {
            inner: Mutex::new(Inner::default()),
            events,
            next_id: AtomicU64::new(1),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn state(&self) -> PrinterState {
        self.lock().tracker.state().clone()
    }

    /// Runs `f` under the lock and emits the events it returns, in order,
    /// before anyone else can change the state.
    pub(crate) fn update<R>(&self, f: impl FnOnce(&mut Inner) -> (R, Vec<PrinterEvent>)) -> R {
        let mut inner = self.lock();
        let (r, events) = f(&mut inner);
        for e in events {
            // No subscribers is fine.
            let _ = self.events.send(e);
        }
        r
    }

    pub(crate) fn read<R>(&self, f: impl FnOnce(&Inner) -> R) -> R {
        f(&self.lock())
    }

    pub(crate) fn log(&self, line: impl Into<String>) {
        let mut line: String = line.into();
        if line.len() > MAX_LOG_LINE {
            let mut cut = MAX_LOG_LINE;
            while !line.is_char_boundary(cut) {
                cut -= 1;
            }
            line.truncate(cut);
        }
        let _ = self.events.send(PrinterEvent::Log { line });
    }

    pub(crate) fn next_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }
}

/// The connection task: one per open WebSocket.
pub(crate) struct ConnTask {
    pub shared: Arc<Shared>,
    pub clock: SharedClock,
    pub tick: std::time::Duration,
    pub outgoing: mpsc::Sender<Message>,
    pub incoming: mpsc::Receiver<Message>,
    pub disconnected: DisconnectSignal,
    pub stop: oneshot::Receiver<()>,
    /// The objects to subscribe to again after `notify_klippy_ready`.
    pub objects: Vec<String>,
    /// The id of a subscription sent from this task, not yet answered.
    pub pending_subscribe: Option<u64>,
}

enum Step {
    Stop,
    Lost,
    Text(String),
    Tick,
    Nothing,
}

impl ConnTask {
    pub(crate) async fn run(mut self) {
        loop {
            let tick = self.clock.sleep(self.tick);
            let step = tokio::select! {
                biased;
                _ = &mut self.stop => Step::Stop,
                () = self.disconnected.wait() => Step::Lost,
                m = self.incoming.recv() => match m {
                    None => Step::Lost,
                    Some(Message::Text(t)) => Step::Text(t),
                    Some(Message::Binary(_)) => Step::Nothing,
                },
                () = tick => Step::Tick,
            };
            match step {
                Step::Stop => break,
                Step::Lost => {
                    self.shared.update(|i| {
                        i.live = false;
                        ((), i.tracker.connection_lost())
                    });
                    break;
                }
                Step::Text(t) => self.handle(&t).await,
                Step::Tick => {
                    let now = self.clock.now();
                    self.shared.update(|i| ((), i.tracker.tick(now)));
                }
                Step::Nothing => {}
            }
        }
        self.shared.update(|i| {
            i.live = false;
            ((), Vec::new())
        });
    }

    fn apply_store(&self, change: impl FnOnce(&mut StatusStore)) {
        self.shared.update(|i| {
            change(&mut i.store);
            let st = i.store.read(&i.heaters);
            ((), i.tracker.apply(&st))
        });
    }

    async fn handle(&mut self, text: &str) {
        match rpc::parse(text) {
            Incoming::Notification { method, params } => match method.as_str() {
                "notify_status_update" => {
                    let diff = params.get(0).cloned().unwrap_or(Value::Null);
                    self.apply_store(|s| s.merge(&diff));
                }
                "notify_klippy_ready" => {
                    // Klipper is back: read its objects afresh (a read, never
                    // a command; nothing from before is replayed).
                    let id = self.shared.next_id();
                    self.pending_subscribe = Some(id);
                    let _ = self
                        .outgoing
                        .send(Message::Text(rpc::subscribe(id, &self.objects)))
                        .await;
                }
                "notify_klippy_shutdown" => self.apply_store(StatusStore::note_shutdown),
                "notify_klippy_disconnected" => {
                    self.apply_store(|s| s.set_klippy_connected(false));
                }
                "notify_gcode_response" => {
                    for line in params.as_array().into_iter().flatten() {
                        if let Some(l) = line.as_str() {
                            self.shared.log(l);
                        }
                    }
                }
                _ => {}
            },
            Incoming::Response { id, result } if Some(id) == self.pending_subscribe => {
                self.pending_subscribe = None;
                match result {
                    Ok(r) => {
                        let status = r.get("status").cloned().unwrap_or(Value::Null);
                        self.apply_store(|s| s.replace(&status));
                    }
                    Err(e) => self.shared.log(format!("subscription refused: {e}")),
                }
            }
            _ => {}
        }
    }
}
