//! The bounded outbound buffer (spec "Connection lifecycle").
//!
//! Events, telemetry and acks the link cannot send at once wait here and are
//! flushed after the next `hello` and `state.snapshot`, oldest first, with
//! their original `ts`. The buffer is bounded. When it is full, state
//! messages (`printer.state`, `printer.telemetry`, `printer.local_settings`,
//! `job.progress`) collapse to the newest per printer and type; if it is still
//! full, the oldest `log`, then the oldest message that is not an `ack` or
//! `result`, is dropped; those go last.
//!
//! Only bridge messages (B → C) are ever held here. Commands are never
//! kept across a reconnect: the link hands each one to the gate as it
//! arrives, where a non-stop command may wait for an earlier one for the
//! same printer (G-07; a stop waits for nothing).

use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex};

use refab_protocol::{BridgeBody, BridgeMessage, PrinterId};
use tokio::sync::Notify;

/// Default capacity, in messages.
pub const DEFAULT_BUFFER_CAPACITY: usize = 4096;

/// A bounded queue of bridge messages waiting to be sent.
#[derive(Debug)]
pub struct OutboundBuffer {
    capacity: usize,
    queue: VecDeque<BridgeMessage>,
    dropped: u64,
}

/// Whether a message type only reports current state (a newer one of the
/// same type for the same printer makes it redundant).
fn is_state(body: &BridgeBody) -> bool {
    matches!(
        body,
        BridgeBody::PrinterState(_)
            | BridgeBody::PrinterTelemetry(_)
            | BridgeBody::PrinterLocalSettings(_)
            | BridgeBody::JobProgress(_)
    )
}

impl OutboundBuffer {
    /// A buffer holding at most `capacity` messages (at least 1).
    pub fn new(capacity: usize) -> Self {
        OutboundBuffer {
            capacity: capacity.max(1),
            queue: VecDeque::new(),
            dropped: 0,
        }
    }

    /// The bound.
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Messages waiting.
    pub fn len(&self) -> usize {
        self.queue.len()
    }

    /// Nothing waiting.
    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    /// Messages dropped or collapsed away because the buffer was full.
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// The oldest message.
    pub fn front(&self) -> Option<&BridgeMessage> {
        self.queue.front()
    }

    /// Remove and return the oldest message.
    pub fn pop_front(&mut self) -> Option<BridgeMessage> {
        self.queue.pop_front()
    }

    /// The waiting messages, oldest first.
    pub fn iter(&self) -> impl Iterator<Item = &BridgeMessage> {
        self.queue.iter()
    }

    /// Add a message, making room if the buffer is full.
    pub fn push(&mut self, message: BridgeMessage) {
        self.queue.push_back(message);
        if self.queue.len() > self.capacity {
            self.collapse_state();
        }
        while self.queue.len() > self.capacity {
            // A log first, then the oldest message that is not a command's
            // ack or result (the server learns a command's outcome only from
            // them), and only if every message is one, the oldest.
            let victim = self
                .queue
                .iter()
                .position(|m| matches!(m.body(), BridgeBody::Log(_)))
                .or_else(|| {
                    self.queue.iter().position(|m| {
                        !matches!(m.body(), BridgeBody::Ack(_) | BridgeBody::Result(_))
                    })
                })
                .unwrap_or(0);
            self.queue.remove(victim);
            self.dropped += 1;
        }
    }

    /// Keep only the newest state message per printer and type.
    fn collapse_state(&mut self) {
        let mut newest: HashSet<(Option<PrinterId>, &'static str)> = HashSet::new();
        let mut keep = vec![true; self.queue.len()];
        for (i, message) in self.queue.iter().enumerate().rev() {
            if is_state(message.body()) {
                let key = (message.printer_id().cloned(), message.body().type_name());
                keep[i] = newest.insert(key);
            }
        }
        let before = self.queue.len();
        let mut flags = keep.into_iter();
        self.queue.retain(|_| flags.next().unwrap_or(true));
        self.dropped += (before - self.queue.len()) as u64;
    }
}

/// The buffer shared between the link and the code that reports events,
/// with a wake-up for the connection task.
#[derive(Clone, Debug)]
pub struct Outbox {
    buffer: Arc<Mutex<OutboundBuffer>>,
    wake: Arc<Notify>,
}

impl Outbox {
    /// An outbox of `capacity` messages.
    pub fn new(capacity: usize) -> Self {
        Outbox {
            buffer: Arc::new(Mutex::new(OutboundBuffer::new(capacity))),
            wake: Arc::new(Notify::new()),
        }
    }

    /// Queue a message and wake the connection task.
    pub fn push(&self, message: BridgeMessage) {
        self.lock().push(message);
        self.wake.notify_one();
    }

    /// Run `f` on the buffer.
    pub fn with<R>(&self, f: impl FnOnce(&mut OutboundBuffer) -> R) -> R {
        f(&mut self.lock())
    }

    /// Wait until something was pushed.
    pub async fn notified(&self) {
        self.wake.notified().await;
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, OutboundBuffer> {
        self.buffer.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use refab_protocol::events::{
        JobFinished, LocalSettings, Log, LogLevel, PrinterState, PrinterStateChanged, Telemetry,
    };
    use refab_protocol::{JobId, MessageId, Timestamp};

    fn id(n: u32) -> MessageId {
        MessageId::parse(&format!("evt_01JD7X8K3M5N6P7Q8R9S{n:06}")).unwrap()
    }

    fn printer(n: u32) -> PrinterId {
        PrinterId::parse(&format!("prn_01JD7X8K3M5N6P7Q8R9S0T1V2{n}")).unwrap()
    }

    fn message(n: u32, printer_id: Option<PrinterId>, body: BridgeBody) -> BridgeMessage {
        let ts = Timestamp::from_unix_seconds(1_796_000_000 + i64::from(n)).unwrap();
        BridgeMessage::new(id(n), ts, printer_id, body).unwrap()
    }

    fn state(n: u32, p: u32, state: PrinterState) -> BridgeMessage {
        let body = BridgeBody::PrinterState(PrinterStateChanged {
            state,
            job_id: None,
        });
        message(n, Some(printer(p)), body)
    }

    fn telemetry(n: u32, p: u32, pct: f64) -> BridgeMessage {
        let body = BridgeBody::PrinterTelemetry(Telemetry {
            temps: vec![],
            progress_pct: Some(pct),
            layer: None,
            eta_s: None,
            job_id: None,
        });
        message(n, Some(printer(p)), body)
    }

    fn finished(n: u32, p: u32) -> BridgeMessage {
        let job = JobId::parse("job_01JD7X8K3M5N6P7Q8R9S0T1V2W").unwrap();
        message(
            n,
            Some(printer(p)),
            BridgeBody::JobFinished(JobFinished { job_id: job }),
        )
    }

    fn log(n: u32) -> BridgeMessage {
        let body = BridgeBody::Log(Log {
            level: LogLevel::Info,
            message: format!("log {n}"),
            target: None,
        });
        message(n, None, body)
    }

    fn ack(n: u32) -> BridgeMessage {
        let body = BridgeBody::Ack(refab_protocol::Ack {
            command_id: MessageId::parse(&format!("cmd_01JD7X8K3M5N6P7Q8R9S{n:06}")).unwrap(),
            status: refab_protocol::AckStatus::Accepted,
            detail: None,
        });
        message(n, None, body)
    }

    #[test]
    fn a_full_buffer_drops_acks_last() {
        let mut buffer = OutboundBuffer::new(3);
        buffer.push(ack(1));
        buffer.push(finished(2, 1));
        buffer.push(log(3));
        buffer.push(ack(4));
        // The log goes first.
        assert_eq!(ids(&buffer), vec![id(1), id(2), id(4)]);
        buffer.push(ack(5));
        // Then the oldest message that is not an ack, though it is newer.
        assert_eq!(ids(&buffer), vec![id(1), id(4), id(5)]);
        buffer.push(ack(6));
        // Only acks: the oldest goes.
        assert_eq!(ids(&buffer), vec![id(4), id(5), id(6)]);
    }

    fn ids(buffer: &OutboundBuffer) -> Vec<MessageId> {
        buffer.iter().map(|m| m.id().clone()).collect()
    }

    #[test]
    fn buffer_bounded_keeps_latest_state_per_printer() {
        let mut buffer = OutboundBuffer::new(6);
        // Under the bound nothing is collapsed: history is kept in order.
        buffer.push(state(1, 1, PrinterState::Printing));
        buffer.push(telemetry(2, 1, 10.0));
        buffer.push(telemetry(3, 2, 50.0));
        buffer.push(telemetry(4, 1, 20.0));
        buffer.push(finished(5, 2));
        buffer.push(state(6, 1, PrinterState::Finishing));
        assert_eq!(buffer.len(), 6);
        assert_eq!(buffer.dropped(), 0);

        // Full: state collapses to the newest per printer and type; the
        // job.finished event is kept; order stays oldest first.
        buffer.push(telemetry(7, 1, 30.0));
        assert_eq!(ids(&buffer), [id(3), id(5), id(6), id(7)]);
        assert_eq!(buffer.dropped(), 3);

        // Thousands of telemetry updates for two printers stay bounded, and
        // the newest state per printer survives.
        let mut buffer = OutboundBuffer::new(8);
        buffer.push(finished(1, 1));
        for n in 0..5000 {
            buffer.push(telemetry(10 + 2 * n, 1, f64::from(n % 100)));
            buffer.push(telemetry(11 + 2 * n, 2, f64::from(n % 100)));
            buffer.push(state(20_000 + n, 2, PrinterState::Printing));
            assert!(buffer.len() <= 8);
        }
        let latest: Vec<_> = buffer.iter().map(|m| m.id().clone()).collect();
        assert!(latest.contains(&id(1)), "the event survives");
        assert!(
            latest.contains(&id(10 + 2 * 4999)),
            "printer 1's newest telemetry"
        );
        assert!(
            latest.contains(&id(11 + 2 * 4999)),
            "printer 2's newest telemetry"
        );
        assert!(
            latest.contains(&id(20_000 + 4999)),
            "printer 2's newest state"
        );

        // Only events left: the oldest log goes first, then the oldest message.
        let mut buffer = OutboundBuffer::new(3);
        buffer.push(finished(1, 1));
        buffer.push(log(2));
        buffer.push(finished(3, 1));
        buffer.push(finished(4, 1));
        assert_eq!(ids(&buffer), [id(1), id(3), id(4)]);
        buffer.push(finished(5, 1));
        assert_eq!(ids(&buffer), [id(3), id(4), id(5)]);
        assert_eq!(buffer.dropped(), 2);

        // Local settings collapse per printer too.
        let mut buffer = OutboundBuffer::new(2);
        for n in 1..=5 {
            let body = BridgeBody::PrinterLocalSettings(LocalSettings {
                allow_auto_approve: n % 2 == 0,
                interrupted_at: None,
            });
            buffer.push(message(n, Some(printer(1)), body));
        }
        assert_eq!(ids(&buffer), [id(5)]);
    }

    #[tokio::test]
    async fn outbox_wakes_the_connection() {
        let outbox = Outbox::new(4);
        outbox.push(log(1));
        // The permit is stored: a later wait returns at once.
        tokio::time::timeout(std::time::Duration::from_secs(1), outbox.notified())
            .await
            .unwrap();
        assert_eq!(outbox.with(|b| b.len()), 1);
        assert_eq!(
            outbox.with(|b| b.pop_front().map(|m| m.id().clone())),
            Some(id(1))
        );
    }
}
