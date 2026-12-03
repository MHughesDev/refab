//! Framing (`worker-protocol.md`, "Framing"): one JSON object per line,
//! UTF-8, ending in `\n`, at most 64 KiB with the newline.

use std::fmt;

use serde::Serialize;
use serde::de::DeserializeOwned;

/// The longest line, newline included: 64 KiB.
pub const MAX_LINE_BYTES: usize = 64 * 1024;

/// Why a line was refused. Each is a protocol error.
#[derive(Debug)]
pub enum FrameError {
    /// Longer than [`MAX_LINE_BYTES`].
    TooLong,
    /// Not one JSON object of a known message (an unknown `type`, a missing
    /// field, another `v`).
    Invalid(serde_json::Error),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FrameError::TooLong => write!(f, "line longer than {MAX_LINE_BYTES} bytes"),
            FrameError::Invalid(e) => write!(f, "not a protocol message: {e}"),
        }
    }
}

impl std::error::Error for FrameError {}

/// Encodes a message as one line, `\n` included. JSON escapes every control
/// character in strings, so the line holds no other newline.
pub fn encode_line<T: Serialize>(message: &T) -> Result<Vec<u8>, FrameError> {
    let mut line = serde_json::to_vec(message).map_err(FrameError::Invalid)?;
    line.push(b'\n');
    if line.len() > MAX_LINE_BYTES {
        return Err(FrameError::TooLong);
    }
    Ok(line)
}

/// Decodes one line, with or without its `\n` (and a `\r` before it).
pub fn decode_line<T: DeserializeOwned>(line: &[u8]) -> Result<T, FrameError> {
    if line.len() > MAX_LINE_BYTES {
        return Err(FrameError::TooLong);
    }
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    serde_json::from_slice(line).map_err(FrameError::Invalid)
}
