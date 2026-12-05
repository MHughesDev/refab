//! Where the core sends events, results and reports for the cloud.
//!
//! In the bridge this is the cloud link's outbox ([`refab_link::LinkHandle`]):
//! sent at once while connected, buffered (bounded, latest state per printer
//! kept) while not. The link is built after the core (it needs the core as
//! its command handler), so the bridge hands the core a [`DeferredSink`] and
//! attaches the link handle to it afterwards.

use std::sync::{Arc, Mutex, OnceLock};

use refab_link::LinkHandle;
use refab_protocol::{BridgeBody, PrinterId};

/// Receives every message the core sends to the cloud.
pub trait EventSink: Send + Sync + 'static {
    /// Queue `body` (printer-scoped when `printer_id` is set).
    fn send(&self, printer_id: Option<PrinterId>, body: BridgeBody);
}

impl EventSink for LinkHandle {
    fn send(&self, printer_id: Option<PrinterId>, body: BridgeBody) {
        let kind = body.type_name();
        if let Err(e) = LinkHandle::send(self, printer_id, body) {
            tracing::warn!(kind, error = %e, "cannot queue a message for the hub");
        }
    }
}

/// A sink attached later. Messages sent before it is attached are dropped:
/// the `state.snapshot` sent on every connect carries the current state.
#[derive(Default)]
pub struct DeferredSink {
    inner: OnceLock<Arc<dyn EventSink>>,
}

impl DeferredSink {
    /// Not attached yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Attach the real sink (once; later calls are ignored).
    pub fn attach(&self, sink: Arc<dyn EventSink>) {
        let _ = self.inner.set(sink);
    }
}

impl EventSink for DeferredSink {
    fn send(&self, printer_id: Option<PrinterId>, body: BridgeBody) {
        if let Some(sink) = self.inner.get() {
            sink.send(printer_id, body);
        }
    }
}

/// Keeps every message, in order. For tests and diagnostics.
#[derive(Default)]
pub struct MemorySink {
    sent: Mutex<Vec<(Option<PrinterId>, BridgeBody)>>,
}

impl MemorySink {
    /// Empty.
    pub fn new() -> Self {
        Self::default()
    }

    /// Everything sent so far.
    pub fn sent(&self) -> Vec<(Option<PrinterId>, BridgeBody)> {
        self.sent.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Forget everything sent so far.
    pub fn clear(&self) {
        self.sent.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
}

impl EventSink for MemorySink {
    fn send(&self, printer_id: Option<PrinterId>, body: BridgeBody) {
        self.sent
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((printer_id, body));
    }
}
