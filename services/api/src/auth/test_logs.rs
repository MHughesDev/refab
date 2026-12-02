//! Capture every log line of the library's unit tests, at TRACE, without
//! the redactor: what the code itself hands to the log (CLAUDE.md rule 5).
//! Process-wide, because a thread-scoped subscriber misses events from
//! tasks other threads run.

use std::sync::{Arc, Mutex, OnceLock};

/// Captured log output.
#[derive(Clone, Default)]
pub struct Capture(Arc<Mutex<Vec<u8>>>);

impl Capture {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }

    /// Fail if any of `secrets` was logged.
    pub fn assert_none(&self, secrets: &[&str]) {
        let logs = self.text();
        for secret in secrets {
            assert!(!secret.is_empty());
            assert!(!logs.contains(secret), "{secret} was logged:\n{logs}");
        }
    }
}

impl std::io::Write for Capture {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Capture {
    type Writer = Capture;

    fn make_writer(&'a self) -> Capture {
        self.clone()
    }
}

static CAPTURE: OnceLock<Capture> = OnceLock::new();

/// The process-wide capture, installed on first use.
pub fn capture() -> Capture {
    CAPTURE
        .get_or_init(|| {
            let capture = Capture::default();
            let subscriber = tracing_subscriber::fmt()
                .with_env_filter(tracing_subscriber::EnvFilter::new("trace"))
                .with_ansi(false)
                .with_writer(capture.clone())
                .finish();
            tracing::subscriber::set_global_default(subscriber).expect("one global subscriber");
            capture
        })
        .clone()
}
