//! The whole server on loopback with the remote link on an in-memory DHT,
//! a phone that pairs with a link key, and a simulated NAT in front of the
//! phone (address- and port-dependent filtering: a packet from outside
//! reaches the phone only from the exact address and port the phone last
//! sent to).

use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use refab_protocol::{PairingCode, Timestamp, TokenKeySet};
use refab_remote_link::{
    Direction, KnockRecord, LinkSecret, encode_knock, from_hex, hour, knock_record_seed,
    open_pc_with, pc_record_seed, seal_knock, slot, to_hex, verify_knock,
};
use rustls::ClientConfig;
use rustls::pki_types::ServerName;
use serde_json::{Value, json};
use tokio::io::{BufReader, DuplexStream, Join};
use tokio::net::{TcpStream, UdpSocket};
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;

use crate::app_config::AppConfig;
use crate::listen::testing::TempDir;
use crate::listen::tests::{Pinned, http};
use crate::listen::{ServerOptions, bind_all_with, serve_bound};
use crate::notifications::TrayNotification;
use crate::remote::keys::{LinkKey, client_config};
use crate::remote::rendezvous::Memory;
use crate::remote::{RemoteLink, RemoteOptions, gate};
use crate::supervise::stubs::{FixedCode, FixedKeys};

/// How long a test waits for something that should happen.
pub const WAIT: Duration = Duration::from_secs(10);

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

pub fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).unwrap();
    b
}

/// The server, running as `run` runs it, supervised by a test tray.
pub struct Server {
    pub ready: Value,
    pub dht: Arc<Memory>,
    pub link: Arc<RemoteLink>,
    /// The link's UDP address.
    pub udp: SocketAddr,
    pub tray_notes: broadcast::Receiver<TrayNotification>,
    _tray_in: DuplexStream,
    _out: tokio::io::Lines<BufReader<DuplexStream>>,
    _task: JoinHandle<Result<(), String>>,
    _dir: TempDir,
}

impl Server {
    pub async fn start() -> Server {
        Self::start_with(false).await
    }

    /// With the real Device Hub wired in, as `run` does, when `hub`.
    pub async fn start_with(hub: bool) -> Server {
        use tokio::io::AsyncBufReadExt;
        let dir = TempDir::new("r01-link");
        let config = AppConfig {
            data_dir: dir.0.clone(),
            listen_addr: "127.0.0.1:0".parse().unwrap(),
        };
        let state = crate::build_state(&config).await.unwrap();
        // A free UDP port for the link, so the PC can publish it.
        let port = std::net::UdpSocket::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let udp: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
        let dht = Arc::new(Memory::default());
        let opts = RemoteOptions {
            bind_ip: "127.0.0.1".parse().unwrap(),
            port: Some(port),
            accept_addr: |_| true,
            rendezvous: Some(dht.clone()),
            discover: false,
            extra_addrs: vec![udp],
            clock: gate::system_clock(),
            poll_every: Duration::from_millis(100),
        };
        let mut bound = bind_all_with(
            &config,
            state,
            Some("127.0.0.1:0".parse().unwrap()),
            false,
            opts,
        )
        .await
        .unwrap();
        if hub {
            bound.hub = Some(crate::hub::Hub::start(&bound.state).await.unwrap());
        }
        let link = bound.remote.clone();
        let tray_notes = bound.state.notifier.subscribe_tray();
        let (tray_in, server_in) = tokio::io::duplex(1 << 16);
        let (server_out, tray_out) = tokio::io::duplex(1 << 16);
        let keys: TokenKeySet = serde_json::from_value(json!({"keys": [
            {"kid": "k1", "alg": "Ed25519", "public_key": "22".repeat(32)}
        ]}))
        .unwrap();
        let opts = ServerOptions {
            lan_addr: None,
            supervised: true,
            token_keys: Arc::new(FixedKeys(keys)),
            bridge_codes: Arc::new(FixedCode(
                PairingCode::parse("ABCD1234").unwrap(),
                Timestamp::from_unix_seconds(1_790_000_000).unwrap(),
            )),
        };
        let task = tokio::spawn(serve_bound(
            bound,
            opts,
            BufReader::new(server_in),
            server_out,
            std::future::pending(),
        ));
        let mut out = BufReader::new(tray_out).lines();
        let line = tokio::time::timeout(WAIT, out.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        Server {
            ready: serde_json::from_str(&line).unwrap(),
            dht,
            link,
            udp,
            tray_notes,
            _tray_in: tray_in,
            _out: out,
            _task: task,
            _dir: dir,
        }
    }

    pub fn addr(&self, which: &str) -> SocketAddr {
        self.ready[which]["addr"].as_str().unwrap().parse().unwrap()
    }

    pub fn tray(&self) -> String {
        self.ready["tray_credential"].as_str().unwrap().to_owned()
    }

    pub fn fingerprint(&self) -> String {
        self.ready["cert_fingerprint"].as_str().unwrap().to_owned()
    }

    /// A request on loopback with `token`.
    pub async fn loopback_as(
        &self,
        token: &str,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> (u16, Value) {
        let mut tcp = TcpStream::connect(self.addr("loopback")).await.unwrap();
        http(&mut tcp, method, path, Some(token), body)
            .await
            .unwrap()
    }

    /// A request on loopback as the tray.
    pub async fn tray_call(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        self.loopback_as(&self.tray(), method, path, body).await
    }

    /// A request on the local-network listener, pinned, as a phone.
    pub async fn lan(
        &self,
        token: Option<&str>,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> (u16, Value) {
        let tcp = TcpStream::connect(self.addr("lan")).await.unwrap();
        let mut tls = tls_over(tcp, &self.fingerprint()).await.unwrap();
        http(&mut tls, method, path, token, body).await.unwrap()
    }

    /// Pair a phone over the local network, with a link key or without.
    pub async fn pair(&self, name: &str, with_link: bool) -> Phone {
        self.pair_with(name, with_link, None).await.0
    }

    /// Pair a phone with `qr` as the tray's QR request body (the welcome
    /// screen's tick, W-09); returns the phone and the claim's answer.
    pub async fn pair_with(
        &self,
        name: &str,
        with_link: bool,
        qr: Option<Value>,
    ) -> (Phone, Value) {
        let (status, qr) = self.tray_call("POST", "/v1/pairing/qr", qr).await;
        assert_eq!(status, 200, "{qr}");
        let (_, code, _) = crate::pairing::parse_payload(qr["payload"].as_str().unwrap()).unwrap();
        let key = LinkKey::generate();
        let mut body = json!({"code": code, "name": name});
        if with_link {
            body["link_key"] = json!(to_hex(&key.public()));
        }
        let (status, res) = self
            .lan(None, "POST", "/v1/pairing/claim", Some(body))
            .await;
        assert_eq!(status, 201, "{res}");
        let link = with_link.then(|| {
            let pc_key = from_hex::<32>(res["pc_link_key"].as_str().unwrap()).unwrap();
            assert_eq!(pc_key, self.link.pc_public_key());
            (
                pc_key,
                LinkSecret::from_hex(res["link_secret"].as_str().unwrap()).unwrap(),
            )
        });
        if !with_link {
            assert!(res.get("pc_link_key").is_none() && res.get("link_secret").is_none());
        }
        let (pc_key, secret) = link.unwrap_or(([0; 32], LinkSecret::new([0; 32])));
        let phone = Phone {
            id: res["phone_id"].as_str().unwrap().to_owned(),
            cred: res["credential"].as_str().unwrap().to_owned(),
            key,
            pc_key,
            secret,
            fingerprint: self.fingerprint(),
        };
        (phone, res)
    }

    /// Give `phone` remote access (the tray's switch for that phone).
    pub async fn remote(&self, phone: &Phone, on: bool) {
        let (status, res) = self
            .tray_call(
                "PATCH",
                &format!("/v1/phones/{}", phone.id),
                Some(json!({"remote": on})),
            )
            .await;
        assert_eq!(status, 200, "{res}");
        assert_eq!(res["phone"]["remote"], json!(on));
    }

    /// Turn the link on or off; returns the status.
    pub async fn switch(&self, on: bool) -> Value {
        let (status, res) = self
            .tray_call("POST", "/v1/remote-link", Some(json!({"enabled": on})))
            .await;
        assert_eq!(status, 200, "{res}");
        res
    }

    /// `GET /v1/phones`'s row for `phone`.
    pub async fn row(&self, phone: &Phone) -> Value {
        let (status, res) = self.tray_call("GET", "/v1/phones", None).await;
        assert_eq!(status, 200, "{res}");
        res["phones"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["phone_id"] == json!(phone.id))
            .cloned()
            .unwrap()
    }

    /// A phone paired with a link key, its remote access on, the link on.
    pub async fn ready_phone(&self, name: &str) -> Phone {
        let p = self.pair(name, true).await;
        self.remote(&p, true).await;
        let status = self.switch(true).await;
        assert_eq!(status["running"], true, "{status}");
        p
    }

    /// The PC record `phone` reads from the DHT now.
    pub async fn pc_addr(&self, phone: &Phone) -> SocketAddr {
        let seed = pc_record_seed(&phone.secret, hour(now()));
        let txt = wait_for(|| self.dht.get(&seed)).await;
        let rec = open_pc_with(&phone.secret.derive(), &txt, now(), |_| true).unwrap();
        assert_eq!(rec.addrs, vec![self.udp]);
        rec.addrs[0]
    }

    /// Publish `phone`'s knock record listing `addrs`.
    pub async fn knock_record(&self, phone: &Phone, addrs: Vec<SocketAddr>) {
        let t = now();
        let txt = seal_knock(
            &phone.secret.derive(),
            &KnockRecord {
                addrs,
                nonce: random(),
                at: t,
            },
            random(),
        );
        crate::remote::rendezvous::Rendezvous::publish(
            &*self.dht,
            knock_record_seed(&phone.secret, slot(t)),
            txt,
        )
        .await
        .unwrap();
    }

    /// The whole way in, as the app does it: read the PC record, publish a
    /// knock record with the NAT's outside address, knock, wait for the
    /// PC's knock to come through the NAT, then QUIC.
    /// Returns once the PC has the connection too: the phone's side of the
    /// handshake finishes first, and a cut in between would leave the
    /// phone's side open until its idle timeout, with nothing served.
    pub async fn connect(&self, phone: &Phone) -> Connected {
        let c = self.connect_as(phone, &phone.key).await.unwrap();
        tokio::time::timeout(WAIT, async {
            while !self.link.connected(&phone.id) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the PC has the connection");
        c
    }

    /// [`Server::connect`] presenting `key` in the QUIC handshake.
    pub async fn connect_as(
        &self,
        phone: &Phone,
        key: &LinkKey,
    ) -> Result<Connected, quinn::ConnectionError> {
        let pc = self.pc_addr(phone).await;
        let nat = Nat::start(pc).await;
        let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        self.knock_record(phone, vec![nat.outside]).await;
        // The PC's knocks reach the NAT, which drops them: the phone has
        // not sent anything to the PC yet.
        wait_for(|| (nat.dropped() > 0).then_some(())).await;
        let d = phone.secret.derive();
        let t = now();
        sock.send_to(
            &encode_knock(&d, Direction::PhoneToPc, slot(t), t, random()),
            nat.inside,
        )
        .await
        .unwrap();
        // Now the PC's knocks come through.
        let mut buf = [0u8; 64];
        let (n, from) = tokio::time::timeout(WAIT, sock.recv_from(&mut buf))
            .await
            .expect("the PC's knock came through the NAT")
            .unwrap();
        assert_eq!(from, nat.inside);
        verify_knock(&d, Direction::PcToPhone, &buf[..n], now()).expect("a valid RFP1");

        let mut endpoint = quinn::Endpoint::new(
            quinn::EndpointConfig::default(),
            None,
            sock.into_std().unwrap(),
            Arc::new(quinn::TokioRuntime),
        )
        .unwrap();
        endpoint.set_default_client_config(client_config(key, phone.pc_key).unwrap());
        let conn = tokio::time::timeout(WAIT, endpoint.connect(nat.inside, "refab").unwrap())
            .await
            .expect("the handshake ends")?;
        Ok(Connected {
            conn,
            _endpoint: endpoint,
            nat,
        })
    }
}

/// Poll `f` until it gives something (or the test times out).
pub async fn wait_for<T>(mut f: impl FnMut() -> Option<T>) -> T {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        if let Some(t) = f() {
            return t;
        }
        assert!(tokio::time::Instant::now() < deadline, "timed out waiting");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A paired phone.
pub struct Phone {
    pub id: String,
    pub cred: String,
    pub key: LinkKey,
    pub pc_key: [u8; 32],
    pub secret: LinkSecret,
    pub fingerprint: String,
}

/// A phone's QUIC connection to the PC.
pub struct Connected {
    pub conn: quinn::Connection,
    _endpoint: quinn::Endpoint,
    pub nat: Nat,
}

pub type Stream = TlsStream<Join<quinn::RecvStream, quinn::SendStream>>;

impl Connected {
    /// A new stream with the phone surface's TLS on it (pinned to the
    /// certificate in the QR code).
    pub async fn stream(&self, fingerprint: &str) -> std::io::Result<Stream> {
        let (send, recv) = self.conn.open_bi().await?;
        tls_over(tokio::io::join(recv, send), fingerprint).await
    }

    /// One request on a new stream.
    pub async fn call(
        &self,
        phone: &Phone,
        token: Option<&str>,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> (u16, Value) {
        let mut s = self.stream(&phone.fingerprint).await.unwrap();
        http(&mut s, method, path, token, body).await.unwrap()
    }

    /// Is the connection closed, within the wait?
    pub async fn closed(&self) -> bool {
        tokio::time::timeout(WAIT, self.conn.closed()).await.is_ok()
    }
}

pub async fn tls_over<S>(io: S, fingerprint: &str) -> std::io::Result<TlsStream<S>>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Pinned {
            fingerprint: fingerprint.to_owned(),
            provider,
        }))
        .with_no_client_auth();
    TlsConnector::from(Arc::new(config))
        .connect(ServerName::try_from("refab-server").unwrap(), io)
        .await
}

/// A NAT in front of one phone, toward one destination: what the phone
/// sends to `inside` leaves from the outside address toward `dest`; what
/// reaches the outside address is passed in only from an address and port
/// the phone sent to (address- and port-dependent filtering), and counted
/// as dropped otherwise. [`Nat::rebind`] gives it a new outside address,
/// as when the phone changes networks.
pub struct Nat {
    pub inside: SocketAddr,
    pub outside: SocketAddr,
    dest: SocketAddr,
    inside_sock: Arc<UdpSocket>,
    out_sock: Arc<Mutex<Arc<UdpSocket>>>,
    phone: Arc<Mutex<Option<SocketAddr>>>,
    opened: Arc<Mutex<HashSet<SocketAddr>>>,
    dropped: Arc<AtomicUsize>,
    out_task: JoinHandle<()>,
    in_task: JoinHandle<()>,
}

impl Nat {
    pub async fn start(dest: SocketAddr) -> Nat {
        let inside = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let outside = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let out_sock = Arc::new(Mutex::new(outside.clone()));
        let phone: Arc<Mutex<Option<SocketAddr>>> = Arc::default();
        let opened: Arc<Mutex<HashSet<SocketAddr>>> = Arc::default();
        let dropped = Arc::new(AtomicUsize::new(0));
        let out_task = {
            let (inside, out_sock, phone, opened) = (
                inside.clone(),
                out_sock.clone(),
                phone.clone(),
                opened.clone(),
            );
            tokio::spawn(async move {
                let mut buf = vec![0u8; 2048];
                while let Ok((n, from)) = inside.recv_from(&mut buf).await {
                    *phone.lock().unwrap() = Some(from);
                    opened.lock().unwrap().insert(dest);
                    let outside = out_sock.lock().unwrap().clone();
                    let _ = outside.send_to(&buf[..n], dest).await;
                }
            })
        };
        let in_task = Self::inbound(
            outside.clone(),
            inside.clone(),
            phone.clone(),
            opened.clone(),
            dropped.clone(),
        );
        Nat {
            inside: inside.local_addr().unwrap(),
            outside: outside.local_addr().unwrap(),
            dest,
            inside_sock: inside,
            out_sock,
            phone,
            opened,
            dropped,
            out_task,
            in_task,
        }
    }

    fn inbound(
        outside: Arc<UdpSocket>,
        inside: Arc<UdpSocket>,
        phone: Arc<Mutex<Option<SocketAddr>>>,
        opened: Arc<Mutex<HashSet<SocketAddr>>>,
        dropped: Arc<AtomicUsize>,
    ) -> JoinHandle<()> {
        tokio::spawn(async move {
            let mut buf = vec![0u8; 2048];
            while let Ok((n, from)) = outside.recv_from(&mut buf).await {
                let to = *phone.lock().unwrap();
                match to {
                    Some(to) if opened.lock().unwrap().contains(&from) => {
                        let _ = inside.send_to(&buf[..n], to).await;
                    }
                    _ => {
                        dropped.fetch_add(1, Ordering::SeqCst);
                    }
                }
            }
        })
    }

    /// A new outside address (a new network): the old one is gone, and
    /// nothing is open on the new one until the phone sends.
    pub async fn rebind(&mut self) {
        let outside = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        self.in_task.abort();
        self.opened.lock().unwrap().clear();
        *self.out_sock.lock().unwrap() = outside.clone();
        self.outside = outside.local_addr().unwrap();
        self.in_task = Self::inbound(
            outside,
            self.inside_sock.clone(),
            self.phone.clone(),
            self.opened.clone(),
            self.dropped.clone(),
        );
        let _ = self.dest;
    }

    /// Send `data` from the phone's side out to the destination, as the
    /// phone's own socket would (a knock on the new network).
    pub async fn send_out(&self, data: &[u8]) {
        self.opened.lock().unwrap().insert(self.dest);
        let outside = self.out_sock.lock().unwrap().clone();
        outside.send_to(data, self.dest).await.unwrap();
    }

    /// Datagrams from outside that were dropped.
    pub fn dropped(&self) -> usize {
        self.dropped.load(Ordering::SeqCst)
    }
}

impl Drop for Nat {
    fn drop(&mut self) {
        self.out_task.abort();
        self.in_task.abort();
    }
}

/// The next tray notification within `within`, if any.
pub async fn next_note(
    rx: &mut broadcast::Receiver<TrayNotification>,
    within: Duration,
) -> Option<TrayNotification> {
    tokio::time::timeout(within, rx.recv()).await.ok()?.ok()
}
