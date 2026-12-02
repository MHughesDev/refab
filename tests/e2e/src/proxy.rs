//! A loopback proxy between the bridge and the server: the "network" of the
//! end-to-end tests.
//!
//! The bridge's link and its pairing requests go to the proxy, which
//! forwards every byte to the server's loopback listener. A test can
//! - **pull** it (every open connection is cut, new ones are refused until
//!   it is plugged back in): the bridge ↔ server connection is lost, as when
//!   the server process dies or the link breaks;
//! - **point** it at another server address (a restarted server);
//! - **watch** the `/hub` WebSocket: every frame in both directions is
//!   decoded (the bridge's are unmasked) and kept, so a test can see which
//!   commands were sent and how the bridge acked them;
//! - **hold** or **repeat** a hub frame on its way to the bridge, or send a
//!   frame the hub sent earlier again (a delayed or repeated delivery).
//!
//! Only the bytes in flight are touched: nothing here signs, mints or
//! changes a command.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

/// Which way a frame went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    /// Hub → bridge.
    ToBridge,
    /// Bridge → hub.
    ToServer,
}

/// One decoded text frame of a `/hub` connection.
#[derive(Clone, Debug)]
pub struct Frame {
    /// The `/hub` connection it was on, counted from 1.
    pub conn: u64,
    pub dir: Dir,
    pub json: Value,
}

/// What to do with a hub → bridge frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hook {
    Forward,
    /// Deliver it this much later (frames after it are not held).
    Hold(Duration),
    /// Deliver it twice, back to back.
    Twice,
}

type HookFn = Box<dyn Fn(&Value) -> Hook + Send + Sync>;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Default)]
struct Inner {
    target: Mutex<Option<SocketAddr>>,
    pulled: AtomicBool,
    conns: Mutex<Vec<JoinHandle<()>>>,
    frames: Mutex<Vec<Frame>>,
    hook: Mutex<Option<HookFn>>,
    to_bridge: Mutex<Option<mpsc::UnboundedSender<Vec<u8>>>>,
    raw: Mutex<HashMap<String, Vec<u8>>>,
    ws_conns: AtomicU64,
}

/// The proxy. Dropping it stops it.
pub struct Proxy {
    addr: SocketAddr,
    inner: Arc<Inner>,
    accept: JoinHandle<()>,
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.accept.abort();
        for c in lock(&self.inner.conns).drain(..) {
            c.abort();
        }
    }
}

impl Proxy {
    /// A proxy on 127.0.0.1 forwarding to `target`.
    pub async fn start(target: SocketAddr) -> Proxy {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("proxy binds");
        let addr = listener.local_addr().unwrap();
        let inner = Arc::new(Inner::default());
        *lock(&inner.target) = Some(target);
        let accepting = inner.clone();
        let accept = tokio::spawn(async move {
            loop {
                let Ok((client, _)) = listener.accept().await else {
                    return;
                };
                if accepting.pulled.load(Ordering::SeqCst) {
                    drop(client);
                    continue;
                }
                let task = tokio::spawn(connection(accepting.clone(), client));
                let mut conns = lock(&accepting.conns);
                conns.retain(|c| !c.is_finished());
                conns.push(task);
            }
        });
        Proxy {
            addr,
            inner,
            accept,
        }
    }

    /// Where the bridge connects.
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Forward new connections to `target` from now on.
    pub fn set_target(&self, target: SocketAddr) {
        *lock(&self.inner.target) = Some(target);
    }

    /// Cut every open connection and refuse new ones.
    pub fn pull(&self) {
        self.inner.pulled.store(true, Ordering::SeqCst);
        for c in lock(&self.inner.conns).drain(..) {
            c.abort();
        }
        *lock(&self.inner.to_bridge) = None;
    }

    /// Accept connections again.
    pub fn plug(&self) {
        self.inner.pulled.store(false, Ordering::SeqCst);
    }

    /// Decide what happens to each hub → bridge frame from now on.
    pub fn set_hook(&self, hook: impl Fn(&Value) -> Hook + Send + Sync + 'static) {
        *lock(&self.inner.hook) = Some(Box::new(hook));
    }

    /// Forward everything again.
    pub fn clear_hook(&self) {
        *lock(&self.inner.hook) = None;
    }

    /// Every decoded frame so far.
    pub fn frames(&self) -> Vec<Frame> {
        lock(&self.inner.frames).clone()
    }

    /// How many `/hub` connections were opened.
    pub fn hub_connections(&self) -> u64 {
        self.inner.ws_conns.load(Ordering::SeqCst)
    }

    /// Hub → bridge commands (every message with an `expires_at`), with the
    /// connection each was on.
    pub fn commands(&self) -> Vec<Frame> {
        self.frames()
            .into_iter()
            .filter(|f| f.dir == Dir::ToBridge && f.json.get("expires_at").is_some())
            .collect()
    }

    /// The commands of one `type`.
    pub fn commands_of(&self, kind: &str) -> Vec<Value> {
        self.commands()
            .into_iter()
            .filter(|f| f.json["type"] == kind)
            .map(|f| f.json)
            .collect()
    }

    /// The bridge's acks of `command_id`, in order: their `payload`.
    pub fn acks_of(&self, command_id: &str) -> Vec<Value> {
        self.frames()
            .into_iter()
            .filter(|f| {
                f.dir == Dir::ToServer
                    && f.json["type"] == "ack"
                    && f.json["payload"]["command_id"] == command_id
            })
            .map(|f| f.json["payload"].clone())
            .collect()
    }

    /// Send the bytes of a command the hub sent earlier to the bridge again,
    /// on the current `/hub` connection. `false` if there is none.
    pub fn redeliver(&self, command_id: &str) -> bool {
        let Some(raw) = lock(&self.inner.raw).get(command_id).cloned() else {
            return false;
        };
        match lock(&self.inner.to_bridge).as_ref() {
            Some(tx) => tx.send(raw).is_ok(),
            None => false,
        }
    }
}

/// Read an HTTP head (through the blank line).
async fn read_head<R: AsyncRead + Unpin>(r: &mut BufReader<R>) -> std::io::Result<Vec<u8>> {
    let mut head = Vec::new();
    loop {
        let n = r.read_until(b'\n', &mut head).await?;
        if n == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        if head.ends_with(b"\r\n\r\n") {
            return Ok(head);
        }
    }
}

/// One WebSocket frame: its bytes as sent, its opcode and its (unmasked)
/// payload.
async fn read_frame<R: AsyncRead + Unpin>(r: &mut R) -> std::io::Result<(Vec<u8>, u8, Vec<u8>)> {
    let mut h = [0u8; 2];
    r.read_exact(&mut h).await?;
    let mut raw = h.to_vec();
    let opcode = h[0] & 0x0f;
    let masked = h[1] & 0x80 != 0;
    let mut len = u64::from(h[1] & 0x7f);
    if len == 126 {
        let mut b = [0u8; 2];
        r.read_exact(&mut b).await?;
        raw.extend_from_slice(&b);
        len = u64::from(u16::from_be_bytes(b));
    } else if len == 127 {
        let mut b = [0u8; 8];
        r.read_exact(&mut b).await?;
        raw.extend_from_slice(&b);
        len = u64::from_be_bytes(b);
    }
    let mut key = [0u8; 4];
    if masked {
        r.read_exact(&mut key).await?;
        raw.extend_from_slice(&key);
    }
    let mut payload = vec![0u8; usize::try_from(len).expect("frame fits in memory")];
    r.read_exact(&mut payload).await?;
    raw.extend_from_slice(&payload);
    if masked {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= key[i % 4];
        }
    }
    Ok((raw, opcode, payload))
}

fn decode(payload: &[u8]) -> Option<Value> {
    serde_json::from_slice(payload).ok()
}

async fn connection(inner: Arc<Inner>, client: TcpStream) {
    let Some(target) = *lock(&inner.target) else {
        return;
    };
    let Ok(server) = TcpStream::connect(target).await else {
        return;
    };
    let mut client = BufReader::new(client);
    let Ok(head) = read_head(&mut client).await else {
        return;
    };
    let is_hub = head.starts_with(b"GET /hub ") || head.starts_with(b"GET /hub?");
    let buffered = client.buffer().to_vec();
    let mut client = client.into_inner();
    let mut server = server;
    if server.write_all(&head).await.is_err() || server.write_all(&buffered).await.is_err() {
        return;
    }
    if !is_hub {
        let _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
        return;
    }

    let conn = inner.ws_conns.fetch_add(1, Ordering::SeqCst) + 1;
    let (cr, mut cw) = client.into_split();
    let (sr, mut sw) = server.into_split();
    let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
    *lock(&inner.to_bridge) = Some(tx.clone());

    let writer = async move {
        while let Some(bytes) = rx.recv().await {
            if cw.write_all(&bytes).await.is_err() {
                return;
            }
        }
    };
    let to_bridge = {
        let inner = inner.clone();
        async move {
            let mut sr = BufReader::new(sr);
            let Ok(head) = read_head(&mut sr).await else {
                return;
            };
            if tx.send(head).is_err() {
                return;
            }
            loop {
                let Ok((raw, opcode, payload)) = read_frame(&mut sr).await else {
                    return;
                };
                let mut action = Hook::Forward;
                if opcode == 1
                    && let Some(json) = decode(&payload)
                {
                    if let Some(id) = json["id"].as_str()
                        && json.get("expires_at").is_some()
                    {
                        lock(&inner.raw).insert(id.to_owned(), raw.clone());
                    }
                    if let Some(hook) = lock(&inner.hook).as_ref() {
                        action = hook(&json);
                    }
                    lock(&inner.frames).push(Frame {
                        conn,
                        dir: Dir::ToBridge,
                        json,
                    });
                }
                match action {
                    Hook::Forward => {
                        let _ = tx.send(raw);
                    }
                    Hook::Twice => {
                        let _ = tx.send(raw.clone());
                        let _ = tx.send(raw);
                    }
                    Hook::Hold(d) => {
                        let tx = tx.clone();
                        tokio::spawn(async move {
                            tokio::time::sleep(d).await;
                            let _ = tx.send(raw);
                        });
                    }
                }
            }
        }
    };
    let to_server = {
        let inner = inner.clone();
        async move {
            let mut cr = BufReader::new(cr);
            loop {
                let Ok((raw, opcode, payload)) = read_frame(&mut cr).await else {
                    return;
                };
                if opcode == 1
                    && let Some(json) = decode(&payload)
                {
                    lock(&inner.frames).push(Frame {
                        conn,
                        dir: Dir::ToServer,
                        json,
                    });
                }
                if sw.write_all(&raw).await.is_err() {
                    return;
                }
            }
        }
    };
    tokio::select! {
        () = writer => {}
        () = to_bridge => {}
        () = to_server => {}
    }
}
