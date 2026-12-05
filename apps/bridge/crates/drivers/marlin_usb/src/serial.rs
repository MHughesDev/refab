//! The real serial port (architecture part `marlin-serial`).
//!
//! [`SerialTransport`] is the production [`StreamTransport`]: the `serialport`
//! crate (MPL-2.0, used unmodified) behind the transport trait (ADR-0020).
//! `serialport` is blocking, so each open port gets two blocking threads
//! (`tokio::task::spawn_blocking`): one reads with a short timeout and
//! forwards bytes to the async side, one writes what the driver sends. A
//! read or write error, or end of stream, fires the connection's disconnect
//! signal (the USB cable was pulled, the port vanished); the driver also
//! watches its own reply timeouts, because a serial port can fail silently.
//!
//! The port is opened with DTR asserted. On an Ender 3 (and most Marlin
//! boards with a USB serial chip) that resets the board, so every `connect`
//! meets a freshly started firmware: nothing from an earlier connection (a
//! halted state after `M112`, half-sent lines) carries over.
//!
//! Not covered by CI (needs hardware): `docs/plan/hardware-checklist-ender3.md`.

use std::io::{self, Read};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc as std_mpsc;
use std::task::{Context, Poll};
use std::time::Duration;

use async_trait::async_trait;
use refab_driver::{
    DisconnectTrigger, StreamConnection, StreamTransport, TransportError, disconnect_signal,
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

/// Baud rates Marlin boards use. The Ender 3 uses 115200.
pub const BAUD_RATES: [u32; 2] = [115_200, 250_000];

/// How long one blocking read or write waits before checking for close.
const POLL: Duration = Duration::from_millis(50);
/// How long a write may stay blocked (flow control, a full buffer) before
/// the port counts as gone.
const WRITE_STALL: Duration = Duration::from_secs(5);
const READ_CHUNK: usize = 256;

/// Which port to open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SerialConfig {
    /// `COM3` on Windows, `/dev/ttyUSB0` on Linux.
    pub port: String,
    pub baud_rate: u32,
}

impl SerialConfig {
    pub fn new(port: impl Into<String>, baud_rate: u32) -> Self {
        SerialConfig {
            port: port.into(),
            baud_rate,
        }
    }
}

/// A serial port the bridge can see.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortInfo {
    pub name: String,
    /// USB vendor and product id, when the system reports them.
    pub usb_ids: Option<(u16, u16)>,
    /// USB product string (e.g. `USB Serial` for a CH340).
    pub product: Option<String>,
}

/// Whether a USB serial port's vendor and product ID are a known 3D-printer
/// board or the USB-serial chip printer boards use (W-09: only these are
/// added by themselves; any other port, such as a phone's modem, is only
/// listed for `Add printer`). A vendor with `None` counts for all its
/// products: those vendors make printers or printer boards only, or the
/// boards Marlin runs on.
pub fn is_printer_board(vid: u16, pid: u16) -> bool {
    const BOARDS: &[(u16, Option<u16>)] = &[
        // WCH (QinHeng) CH340, CH341, CH343, CH9102: most Creality and Anet boards.
        (0x1a86, Some(0x7523)),
        (0x1a86, Some(0x5523)),
        (0x1a86, Some(0x55d3)),
        (0x1a86, Some(0x55d4)),
        // Silicon Labs CP210x.
        (0x10c4, Some(0xea60)),
        // FTDI FT232R and FT230X.
        (0x0403, Some(0x6001)),
        (0x0403, Some(0x6015)),
        // STM32 virtual COM port: BigTreeTech SKR and other 32-bit boards.
        (0x0483, Some(0x5740)),
        // Marlin's own ID on LPC176x boards (SKR 1.3/1.4).
        (0x1d50, Some(0x6029)),
        // Teensy (Printrboard and others).
        (0x16c0, Some(0x0483)),
        // Prusa Research.
        (0x2c99, None),
        // Arduino (Mega 2560 with RAMPS): arduino.cc and arduino.org.
        (0x2341, None),
        (0x2a03, None),
    ];
    BOARDS
        .iter()
        .any(|&(v, p)| v == vid && p.is_none_or(|p| p == pid))
}

/// The serial ports on this machine.
pub fn list_ports() -> Result<Vec<PortInfo>, TransportError> {
    let ports = serialport::available_ports()
        .map_err(|e| TransportError::Unavailable(format!("cannot list serial ports: {e}")))?;
    Ok(ports
        .into_iter()
        .map(|p| match p.port_type {
            serialport::SerialPortType::UsbPort(usb) => PortInfo {
                name: p.port_name,
                usb_ids: Some((usb.vid, usb.pid)),
                product: usb.product,
            },
            _ => PortInfo {
                name: p.port_name,
                usb_ids: None,
                product: None,
            },
        })
        .collect())
}

struct Session {
    stop: Arc<AtomicBool>,
    trigger: Arc<DisconnectTrigger>,
    threads: Vec<JoinHandle<()>>,
}

/// The production serial transport.
pub struct SerialTransport {
    config: SerialConfig,
    session: Option<Session>,
}

impl std::fmt::Debug for SerialTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SerialTransport")
            .field("config", &self.config)
            .field("open", &self.session.is_some())
            .finish()
    }
}

impl SerialTransport {
    pub fn new(config: SerialConfig) -> Self {
        SerialTransport {
            config,
            session: None,
        }
    }

    async fn end_session(&mut self) {
        if let Some(s) = self.session.take() {
            s.stop.store(true, Ordering::SeqCst);
            s.trigger.fire();
            // The threads notice `stop` within one poll and drop the port,
            // so it can be opened again at once.
            for t in s.threads {
                let _ = t.await;
            }
        }
    }
}

fn open_error(e: serialport::Error) -> TransportError {
    TransportError::Unavailable(format!("cannot open the serial port: {e}"))
}

#[async_trait]
impl StreamTransport for SerialTransport {
    async fn open(&mut self) -> Result<StreamConnection, TransportError> {
        self.end_session().await;
        let config = self.config.clone();
        let port = tokio::task::spawn_blocking(move || {
            serialport::new(config.port.as_str(), config.baud_rate)
                .timeout(POLL)
                .dtr_on_open(true)
                .open()
        })
        .await
        .map_err(|e| TransportError::Unavailable(format!("opening the port failed: {e}")))?
        .map_err(open_error)?;
        let writer_port = port.try_clone().map_err(open_error)?;

        let (trigger, signal) = disconnect_signal();
        let trigger = Arc::new(trigger);
        let stop = Arc::new(AtomicBool::new(false));
        let failed = Arc::new(AtomicBool::new(false));
        let (rx_tx, rx_rx) = mpsc::channel::<Vec<u8>>(64);
        let (tx_tx, tx_rx) = std_mpsc::channel::<Vec<u8>>();

        let reader = {
            let (stop, trigger, failed) = (stop.clone(), trigger.clone(), failed.clone());
            let mut port = port;
            tokio::task::spawn_blocking(move || {
                let mut buf = [0u8; READ_CHUNK];
                while !stop.load(Ordering::SeqCst) {
                    match port.read(&mut buf) {
                        Ok(0) => break, // end of stream: the device is gone
                        Ok(n) => {
                            if rx_tx.blocking_send(buf[..n].to_vec()).is_err() {
                                return; // the driver dropped the stream
                            }
                        }
                        Err(e) if is_transient(&e) => continue,
                        Err(_) => break,
                    }
                }
                if !stop.load(Ordering::SeqCst) {
                    failed.store(true, Ordering::SeqCst);
                    trigger.fire();
                }
            })
        };
        let writer = {
            let (stop, trigger, failed) = (stop.clone(), trigger.clone(), failed.clone());
            let mut port = writer_port;
            tokio::task::spawn_blocking(move || {
                while !stop.load(Ordering::SeqCst) {
                    let chunk = match tx_rx.recv_timeout(POLL) {
                        Ok(c) => c,
                        Err(std_mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(std_mpsc::RecvTimeoutError::Disconnected) => return,
                    };
                    if write_all(&mut *port, &chunk, &stop).is_err() {
                        if !stop.load(Ordering::SeqCst) {
                            failed.store(true, Ordering::SeqCst);
                            trigger.fire();
                        }
                        return;
                    }
                }
            })
        };

        self.session = Some(Session {
            stop,
            trigger,
            threads: vec![reader, writer],
        });
        Ok(StreamConnection {
            stream: Box::new(SerialStream {
                rx: rx_rx,
                pending: Vec::new(),
                tx: tx_tx,
                failed,
            }),
            disconnected: signal,
        })
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.end_session().await;
        Ok(())
    }
}

fn is_transient(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

/// Writes everything, retrying short timeouts for up to [`WRITE_STALL`].
fn write_all(
    port: &mut dyn serialport::SerialPort,
    mut buf: &[u8],
    stop: &AtomicBool,
) -> io::Result<()> {
    let mut stalled = Duration::ZERO;
    while !buf.is_empty() {
        if stop.load(Ordering::SeqCst) {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        match port.write(buf) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => {
                buf = &buf[n..];
                stalled = Duration::ZERO;
            }
            Err(e) if is_transient(&e) => {
                stalled += POLL;
                if stalled >= WRITE_STALL {
                    return Err(e);
                }
            }
            Err(e) => return Err(e),
        }
    }
    port.flush()
}

/// The async side of an open port.
struct SerialStream {
    rx: mpsc::Receiver<Vec<u8>>,
    pending: Vec<u8>,
    tx: std_mpsc::Sender<Vec<u8>>,
    failed: Arc<AtomicBool>,
}

impl AsyncRead for SerialStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if self.pending.is_empty() {
            match self.rx.poll_recv(cx) {
                Poll::Ready(Some(chunk)) => self.pending = chunk,
                // The reader thread ended: end of stream.
                Poll::Ready(None) => return Poll::Ready(Ok(())),
                Poll::Pending => return Poll::Pending,
            }
        }
        let n = self.pending.len().min(buf.remaining());
        buf.put_slice(&self.pending[..n]);
        self.pending.drain(..n);
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for SerialStream {
    fn poll_write(
        self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        if self.failed.load(Ordering::SeqCst) {
            return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()));
        }
        match self.tx.send(buf.to_vec()) {
            Ok(()) => Poll::Ready(Ok(buf.len())),
            Err(_) => Poll::Ready(Err(io::ErrorKind::BrokenPipe.into())),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        // The writer thread flushes after every chunk; a failure shows up
        // on the next write and as the disconnect signal.
        if self.failed.load(Ordering::SeqCst) {
            return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()));
        }
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// W-09: only printer boards and the chips they use are added by
    /// themselves; a phone's modem port is not (seen on the owner's PC: a
    /// Samsung phone's `USB Serial Device`, 04E8:6860).
    #[test]
    fn printer_board_list() {
        assert!(is_printer_board(0x1a86, 0x7523), "CH340 (Ender-3 V2 Neo)");
        assert!(is_printer_board(0x10c4, 0xea60), "CP2102");
        assert!(is_printer_board(0x0483, 0x5740), "STM32 VCP");
        assert!(is_printer_board(0x2c99, 0x0002), "Prusa, any product");
        assert!(is_printer_board(0x2341, 0x0042), "Arduino Mega 2560");
        assert!(!is_printer_board(0x04e8, 0x6860), "Samsung phone modem");
        assert!(!is_printer_board(0x18d1, 0x4ee7), "Google phone");
        assert!(
            !is_printer_board(0x1a86, 0xe008),
            "a WCH product that is not a serial chip"
        );
        assert!(
            !is_printer_board(0x0403, 0x6010),
            "an FTDI part not used on printer boards"
        );
    }

    #[tokio::test]
    async fn opening_a_missing_port_is_unavailable() {
        let name = if cfg!(windows) {
            "COM250"
        } else {
            "/dev/refab-no-such-serial-port"
        };
        let mut t = SerialTransport::new(SerialConfig::new(name, 115_200));
        match t.open().await {
            Err(TransportError::Unavailable(why)) => assert!(why.contains("serial port"), "{why}"),
            Err(e) => panic!("expected Unavailable, got {e}"),
            Ok(_) => panic!("opened a port that does not exist"),
        }
        // Closing what never opened is fine.
        t.close().await.unwrap();
    }

    #[test]
    fn listing_ports_does_not_fail() {
        // May be empty on CI machines; it must not error out.
        let _ = list_ports();
    }

    #[test]
    fn transport_is_dyn_compatible() {
        let t: Box<dyn StreamTransport> = Box::new(SerialTransport::new(SerialConfig::new(
            "COM3",
            BAUD_RATES[0],
        )));
        drop(t);
    }
}
