//! Every log line of the test process, captured once per test binary, so a
//! test can prove a secret never reached any log (CLAUDE.md rule 5).
//!
//! The subscriber records every level the crates emit (TRACE included) with
//! no redaction of its own, and `log` records (sqlx, tungstenite, hyper) are
//! forwarded to it. The server's own writer redacts on top of what is
//! checked here, so this capture is stricter than production.

use std::io::Write;
use std::sync::{Arc, Mutex, OnceLock};

use tracing_subscriber::fmt::MakeWriter;

#[derive(Clone, Default)]
struct Buffer(Arc<Mutex<Vec<u8>>>);

impl Write for Buffer {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Buffer {
    type Writer = Buffer;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

static CAPTURE: OnceLock<Buffer> = OnceLock::new();

/// Start capturing (idempotent). Call at the start of every test.
pub fn capture() {
    CAPTURE.get_or_init(|| {
        let buffer = Buffer::default();
        let _ = tracing_log::LogTracer::init();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_ansi(false)
            .with_writer(buffer.clone())
            .finish();
        let _ = tracing::subscriber::set_global_default(subscriber);
        buffer
    });
}

/// Everything logged so far by every test in this binary.
pub fn text() -> String {
    CAPTURE.get().map_or_else(String::new, |b| {
        String::from_utf8_lossy(&b.0.lock().unwrap_or_else(|e| e.into_inner())).into_owned()
    })
}

/// Has any log line held `needle`?
pub fn contains(needle: &str) -> bool {
    text().contains(needle)
}
