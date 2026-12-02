//! Reading lines from a serial byte stream.
//!
//! A serial line carries noise (a board resetting at another baud rate, a
//! half-sent line), so lines are decoded leniently (invalid UTF-8 replaced)
//! and capped in length instead of failing the connection. Reading is cancel
//! safe: a partial line stays buffered when `next_line` is dropped in a
//! `select!`.

use std::io;

use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};

/// Longest line kept; anything longer is cut into pieces.
pub const MAX_LINE: usize = 1024;

/// Reads `\n`-terminated lines (a trailing `\r` is dropped).
#[derive(Debug)]
pub struct LineReader<R> {
    inner: BufReader<R>,
    buf: Vec<u8>,
    eof: bool,
}

impl<R: AsyncRead + Unpin> LineReader<R> {
    pub fn new(inner: R) -> Self {
        LineReader {
            inner: BufReader::new(inner),
            buf: Vec::new(),
            eof: false,
        }
    }

    /// The next line, `None` at end of stream. Cancel safe.
    pub async fn next_line(&mut self) -> io::Result<Option<String>> {
        loop {
            let window = &self.buf[..self.buf.len().min(MAX_LINE + 1)];
            if let Some(pos) = window.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = self.buf.drain(..=pos).collect();
                return Ok(Some(decode(&line[..line.len() - 1])));
            }
            if self.buf.len() >= MAX_LINE {
                let line: Vec<u8> = self.buf.drain(..MAX_LINE).collect();
                return Ok(Some(decode(&line)));
            }
            if self.eof {
                if self.buf.is_empty() {
                    return Ok(None);
                }
                let line = std::mem::take(&mut self.buf);
                return Ok(Some(decode(&line)));
            }
            // `fill_buf` + `consume` keeps every byte read in `self.buf`, so
            // nothing is lost if this future is dropped.
            let chunk = self.inner.fill_buf().await?;
            if chunk.is_empty() {
                self.eof = true;
                continue;
            }
            let n = chunk.len();
            self.buf.extend_from_slice(chunk);
            self.inner.consume(n);
        }
    }
}

fn decode(bytes: &[u8]) -> String {
    let bytes = bytes.strip_suffix(b"\r").unwrap_or(bytes);
    String::from_utf8_lossy(bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    #[tokio::test]
    async fn lines_crlf_noise_and_eof() {
        let (mut a, b) = tokio::io::duplex(256);
        a.write_all(b"ok\r\n\xff\xfestart\nT:20.0 /0.0")
            .await
            .unwrap();
        drop(a);
        let mut r = LineReader::new(b);
        assert_eq!(r.next_line().await.unwrap().as_deref(), Some("ok"));
        assert_eq!(
            r.next_line().await.unwrap().as_deref(),
            Some("\u{fffd}\u{fffd}start")
        );
        assert_eq!(r.next_line().await.unwrap().as_deref(), Some("T:20.0 /0.0"));
        assert_eq!(r.next_line().await.unwrap(), None);
    }

    #[tokio::test]
    async fn long_lines_are_cut() {
        let (mut a, b) = tokio::io::duplex(4096);
        a.write_all(&vec![b'x'; MAX_LINE + 10]).await.unwrap();
        a.write_all(b"\n").await.unwrap();
        drop(a);
        let mut r = LineReader::new(b);
        assert_eq!(r.next_line().await.unwrap().unwrap().len(), MAX_LINE);
        assert_eq!(r.next_line().await.unwrap().unwrap().len(), 10);
    }
}
