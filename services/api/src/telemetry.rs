//! Logging with secrets kept out (CLAUDE.md rule 5).
//!
//! The first defence is the code: secrets are [`refab_protocol::Secret`]s
//! (redacted in `Debug` and `Display`), request logs name the route template
//! and never the URL, headers or body, and SQL statement logging is off.
//! The second is this module's writer: every formatted log line passes
//! through [`redact`] before it is written, which masks anything shaped like
//! a bearer token, a JWT, a presigned-URL signature, an access code field or
//! a password in a connection URL.

use std::io::{self, Write};

use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::MakeWriter;

const MASK: &str = "<redacted>";

/// Query parameters and fields whose values are secrets.
const SECRET_KEYS: &[&str] = &[
    "x-amz-signature",
    "x-amz-credential",
    "x-amz-security-token",
    "sig",
    "signature",
    "token",
    "access_token",
    "id_token",
    "refresh_token",
    "access_code",
    "password",
    "secret",
    "client_secret",
    "api_key",
    "apikey",
    "authorization",
];

fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~' | '+' | '/' | '=' | '%')
}

/// Mask secrets in one piece of log text.
pub fn redact(input: &str) -> String {
    let mut s = mask_jwts(input);
    s = mask_after_word(&s, "bearer ");
    s = mask_after_word(&s, "basic ");
    s = mask_key_values(&s);
    mask_url_passwords(&s)
}

/// `eyJ…`.`…`.`…`: a JWT (header, payload, signature in base64url).
fn mask_jwts(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("eyJ") {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let end = tail
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
            .unwrap_or(tail.len());
        let candidate = &tail[..end];
        if candidate.split('.').filter(|p| !p.is_empty()).count() >= 2 {
            out.push_str(MASK);
        } else {
            out.push_str(candidate);
        }
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

/// `Bearer <token>` (any case).
fn mask_after_word(s: &str, word: &str) -> String {
    let lower = s.to_ascii_lowercase();
    let mut out = String::with_capacity(s.len());
    let mut pos = 0;
    while let Some(i) = lower[pos..].find(word) {
        let start = pos + i + word.len();
        out.push_str(&s[pos..start]);
        let end = s[start..]
            .find(|c: char| !is_token_char(c))
            .map_or(s.len(), |e| start + e);
        if end > start {
            out.push_str(MASK);
        }
        pos = end;
    }
    out.push_str(&s[pos..]);
    out
}

/// `key=value`, `key: value`, `"key":"value"` for every secret key.
fn mask_key_values(s: &str) -> String {
    let lower = s.to_ascii_lowercase();
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut pos = 0;
    let mut i = 0;
    while i < s.len() {
        let hit = SECRET_KEYS.iter().find(|k| {
            lower[i..].starts_with(*k)
                && (i == 0 || !is_word_byte(bytes[i - 1]))
                && !s[i + k.len()..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
        });
        let Some(k) = hit else {
            i += s[i..].chars().next().map_or(1, char::len_utf8);
            continue;
        };
        let mut j = i + k.len();
        // Skip a closing quote, separators, an opening quote.
        while j < s.len() && matches!(bytes[j], b'"' | b'\'' | b' ') {
            j += 1;
        }
        if j < s.len() && matches!(bytes[j], b'=' | b':') {
            j += 1;
            while j < s.len() && matches!(bytes[j], b' ' | b'"' | b'\'') {
                j += 1;
            }
            let end = s[j..]
                .find(|c: char| {
                    !is_token_char(c)
                        && c != ':'
                        && c != '@'
                        && c != '!'
                        && c != '#'
                        && c != '$'
                        && c != '*'
                })
                .map_or(s.len(), |e| j + e);
            if end > j && !s[j..end].starts_with(MASK) {
                out.push_str(&s[pos..j]);
                out.push_str(MASK);
                pos = end;
                i = end;
                continue;
            }
        }
        i += k.len();
    }
    out.push_str(&s[pos..]);
    out
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

/// `scheme://user:password@host` → `scheme://user:<redacted>@host`.
fn mask_url_passwords(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("://") {
        let after = i + 3;
        out.push_str(&rest[..after]);
        let tail = &rest[after..];
        let auth_end = tail.find(['/', ' ', '"', '?', '#']).unwrap_or(tail.len());
        let auth = &tail[..auth_end];
        match (auth.rfind('@'), auth.find(':')) {
            (Some(at), Some(colon)) if colon < at => {
                out.push_str(&auth[..=colon]);
                out.push_str(MASK);
                out.push_str(&auth[at..]);
                rest = &tail[auth_end..];
            }
            _ => rest = tail,
        }
    }
    out.push_str(rest);
    out
}

/// A writer that redacts each line before passing it on.
pub struct RedactingWriter<W: Write> {
    inner: W,
    buf: Vec<u8>,
}

impl<W: Write> Write for RedactingWriter<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if !self.buf.is_empty() {
            let text = String::from_utf8_lossy(&self.buf);
            self.inner.write_all(redact(&text).as_bytes())?;
            self.buf.clear();
        }
        self.inner.flush()
    }
}

impl<W: Write> Drop for RedactingWriter<W> {
    fn drop(&mut self) {
        let _ = self.flush();
    }
}

/// Makes [`RedactingWriter`]s around another writer factory.
#[derive(Clone)]
pub struct Redacting<M>(pub M);

impl<'a, M: MakeWriter<'a>> MakeWriter<'a> for Redacting<M> {
    type Writer = RedactingWriter<M::Writer>;

    fn make_writer(&'a self) -> Self::Writer {
        RedactingWriter {
            inner: self.0.make_writer(),
            buf: Vec::new(),
        }
    }
}

/// The API's log subscriber writing to `writer` through the redactor, with
/// `RUST_LOG` (default `info`). Tests capture logs with the same layer.
pub fn subscriber<M>(writer: M, filter: &str) -> impl tracing::Subscriber + Send + Sync
where
    M: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_new(filter).unwrap_or_else(|_| EnvFilter::new("info")))
        .with_ansi(false)
        .with_target(true)
        .with_writer(Redacting(writer))
        .finish()
}

/// The filter without `RUST_LOG`: `info`, with the remote link's DHT socket
/// at ERROR (its Windows read timeouts are logged as warnings about 15 times
/// a second; supervision-channel.md, `RUST_LOG`).
pub const DEFAULT_FILTER: &str = "info,mainline::rpc::socket=error";

/// Install the subscriber for the process, writing to stderr.
pub fn init() {
    let filter = std::env::var("RUST_LOG").unwrap_or_else(|_| DEFAULT_FILTER.into());
    let _ = tracing::subscriber::set_global_default(subscriber(io::stderr, &filter));
}

#[cfg(test)]
mod tests {
    use super::*;

    const JWT: &str = "eyJhbGciOiJFZERTQSJ9.eyJzdWIiOiJ1c2VyXzEifQ.c2lnbmF0dXJlLWJ5dGVz";

    #[test]
    fn masks_jwts_and_bearer_tokens() {
        let out = redact(&format!("auth failed for {JWT} and Bearer abc.def-123 ok"));
        assert!(!out.contains("eyJ"), "{out}");
        assert!(!out.contains("abc.def-123"), "{out}");
        assert!(out.ends_with(" ok"));
    }

    #[test]
    fn masks_presigned_signatures() {
        let url = "https://x.r2.cloudflarestorage.com/b/k?X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential=AKID%2F2026&X-Amz-Signature=deadbeef01";
        let out = redact(url);
        assert!(!out.contains("deadbeef01"), "{out}");
        assert!(!out.contains("AKID"), "{out}");
        assert!(out.contains("X-Amz-Algorithm=AWS4-HMAC-SHA256"), "{out}");
        let local = redact("http://127.0.0.1/v1/local-objects/a/b?exp=1&sig=00ff00ff");
        assert!(!local.contains("00ff00ff"), "{local}");
        assert!(local.contains("exp=1"));
    }

    #[test]
    fn masks_access_code_fields_and_url_passwords() {
        for line in [
            r#"{"name":"P1","access_code":"SECRET-1234"}"#,
            "access_code=SECRET-1234",
            "access_code: SECRET-1234",
            "password='SECRET-1234'",
        ] {
            let out = redact(line);
            assert!(!out.contains("SECRET-1234"), "{line} -> {out}");
        }
        let out = redact("connect postgres://refab_api:hunter2@db:5432/refab failed");
        assert!(!out.contains("hunter2"), "{out}");
        assert!(out.contains("refab_api:"), "{out}");
    }

    #[test]
    fn leaves_ordinary_text_alone() {
        let line =
            "settings.changed printer prn_01JD7X8K3M5N6P7Q8R9S0T1V2W version=3 tokens_used=4";
        assert_eq!(redact(line), line);
    }

    /// A writer into a shared buffer, for reading what the subscriber wrote.
    #[derive(Clone, Default)]
    struct Captured(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl io::Write for Captured {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(data);
            Ok(data.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn dht_socket_timeouts_never_flood_the_log() {
        let out = Captured::default();
        let writer = out.clone();
        let sub = subscriber(move || writer.clone(), DEFAULT_FILTER);
        tracing::subscriber::with_default(sub, || {
            tracing::warn!(target: "mainline::rpc::socket", "IO error (os error 10060)");
            tracing::error!(target: "mainline::rpc::socket", "socket closed");
            tracing::warn!(target: "mainline::rpc", "kept warning");
            tracing::info!(target: "refab_api::remote", "kept info");
        });
        let text = String::from_utf8(out.0.lock().unwrap().clone()).unwrap();
        assert!(!text.contains("os error 10060"), "{text}");
        assert!(text.contains("socket closed"), "{text}");
        assert!(text.contains("kept warning"), "{text}");
        assert!(text.contains("kept info"), "{text}");
    }
}
