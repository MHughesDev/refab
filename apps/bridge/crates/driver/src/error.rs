//! Driver and transport errors.

use std::fmt;
use std::io;

use crate::types::PrinterState;

/// `Result` with [`DriverError`] as the default error, as the trait uses it.
pub type Result<T, E = DriverError> = std::result::Result<T, E>;

/// Why a transport could not be used.
#[derive(Debug)]
pub enum TransportError {
    /// The device or host is not there (unplugged, unreachable).
    Unavailable(String),
    /// The connection was open and is now gone.
    Closed,
    /// The other side answered with something the transport cannot carry.
    Protocol(String),
    Io(io::Error),
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TransportError::Unavailable(why) => write!(f, "transport unavailable: {why}"),
            TransportError::Closed => f.write_str("transport closed"),
            TransportError::Protocol(why) => write!(f, "transport protocol error: {why}"),
            TransportError::Io(e) => write!(f, "transport I/O error: {e}"),
        }
    }
}

impl std::error::Error for TransportError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            TransportError::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for TransportError {
    fn from(e: io::Error) -> Self {
        TransportError::Io(e)
    }
}

/// Why a driver call failed.
#[derive(Debug)]
pub enum DriverError {
    /// `connect` has not succeeded, or the printer was disconnected since.
    NotConnected,
    /// The printer cannot do this (see `Capabilities`).
    Unsupported(String),
    /// Not allowed in the printer's current state.
    WrongState {
        action: &'static str,
        state: PrinterState,
    },
    /// A value outside what the printer accepts (e.g. over its max temperature).
    InvalidArgument(String),
    /// The printer did not answer in time.
    Timeout(String),
    /// The connection to the printer was lost during the call.
    Disconnected,
    /// The printer reported an error.
    Printer {
        code: String,
        message: String,
    },
    /// The printer said something the driver does not understand.
    Protocol(String),
    Transport(TransportError),
    Io(io::Error),
}

impl fmt::Display for DriverError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DriverError::NotConnected => f.write_str("printer not connected"),
            DriverError::Unsupported(what) => write!(f, "not supported by this printer: {what}"),
            DriverError::WrongState { action, state } => {
                write!(f, "cannot {action} while the printer is {state}")
            }
            DriverError::InvalidArgument(why) => write!(f, "invalid argument: {why}"),
            DriverError::Timeout(what) => write!(f, "printer did not answer in time: {what}"),
            DriverError::Disconnected => f.write_str("printer disconnected"),
            DriverError::Printer { code, message } => {
                write!(f, "printer error {code}: {message}")
            }
            DriverError::Protocol(why) => write!(f, "printer protocol error: {why}"),
            DriverError::Transport(e) => write!(f, "{e}"),
            DriverError::Io(e) => write!(f, "I/O error: {e}"),
        }
    }
}

impl std::error::Error for DriverError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            DriverError::Transport(e) => Some(e),
            DriverError::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<TransportError> for DriverError {
    fn from(e: TransportError) -> Self {
        DriverError::Transport(e)
    }
}

impl From<io::Error> for DriverError {
    fn from(e: io::Error) -> Self {
        DriverError::Io(e)
    }
}
