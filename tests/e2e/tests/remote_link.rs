//! The remote link end to end with both real halves (ADR-0055,
//! remote-link.md): the server's `remote` module and the phone's own
//! library (`refab-link-mobile`, what the Android app loads), on loopback
//! with an in-memory DHT. The phone pairs with a link key, a person turns
//! the link and the phone's remote access on in the tray, the phone's
//! library looks up the PC record, knocks and connects over QUIC with raw
//! keys, and the app's pinned HTTPS goes through the library's local port
//! (token first) to `GET /v1/printers` with the phone's credential.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use refab_api::remote::RemoteOptions;
use refab_api::remote::rendezvous::{Memory, Rendezvous as ServerRendezvous};
use refab_api::secrets::MemorySecretStore;
use refab_e2e::phone::{Phone, pinned_tls};
use refab_e2e::server::Server;
use refab_link_mobile::{BoxFuture, Link, LinkConfig, LinkKey, LinkState, Options, Rendezvous};
use refab_remote_link::{LinkSecret, from_hex, to_hex};
use rustls::pki_types::ServerName;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

/// The phone library's view of the server's in-memory DHT: one shared
/// store, as the real DHT is.
struct Shared(Arc<Memory>);

impl Rendezvous for Shared {
    fn lookup<'a>(&'a self, seed: &'a [u8; 32]) -> BoxFuture<'a, Option<String>> {
        Box::pin(async move { self.0.get(seed) })
    }

    fn publish<'a>(&'a self, seed: &'a [u8; 32], value: String) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            let _ = ServerRendezvous::publish(&*self.0, *seed, value).await;
        })
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn free_udp() -> SocketAddr {
    std::net::UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
}

/// One HTTP/1.1 request; the status and JSON body.
async fn http<S: AsyncRead + AsyncWrite + Unpin>(
    s: &mut S,
    path: &str,
    token: &str,
) -> (u16, Value) {
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: refab\r\nAuthorization: Bearer {token}\r\nContent-Length: 0\r\n\r\n"
    );
    s.write_all(req.as_bytes()).await.unwrap();
    s.flush().await.unwrap();
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut b = [0u8; 1];
        assert_eq!(s.read(&mut b).await.unwrap(), 1, "the answer ended early");
        head.push(b[0]);
    }
    let head = String::from_utf8_lossy(&head).to_ascii_lowercase();
    let status: u16 = head[9..12].parse().unwrap();
    let len: usize = head
        .lines()
        .find_map(|l| l.strip_prefix("content-length:"))
        .map_or(0, |v| v.trim().parse().unwrap());
    let mut body = vec![0u8; len];
    s.read_exact(&mut body).await.unwrap();
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_phone_library_reaches_the_server_over_the_link() {
    let dir = std::env::temp_dir().join(format!("refab-e2e-link-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let dht = Arc::new(Memory::default());
    let udp = free_udp();
    let remote = RemoteOptions {
        bind_ip: udp.ip(),
        port: Some(udp.port()),
        accept_addr: |_| true,
        rendezvous: Some(dht.clone()),
        discover: false,
        extra_addrs: vec![udp],
        clock: refab_api::remote::gate::system_clock(),
        poll_every: Duration::from_millis(100),
    };
    let mut server = Server::start_with_remote(
        &dir,
        free_port(),
        Some(free_port()),
        Arc::new(MemorySecretStore::default()),
        remote,
    )
    .await;

    // Pair over the local network with the phone library's link key.
    let (status, qr) = server.tray("POST", "/v1/pairing/qr", None).await;
    assert_eq!(status, 200, "{qr}");
    let (phone, code) = Phone::scanned(qr["payload"].as_str().unwrap());
    let key = LinkKey::generate();
    let (status, res) = phone
        .call_as(
            None,
            "POST",
            "/v1/pairing/claim",
            Some(json!({"code": code, "name": "Pixel 8", "link_key": to_hex(&key.public())})),
        )
        .await;
    assert_eq!(status, 201, "{res}");
    let phone_id = res["phone_id"].as_str().unwrap().to_owned();
    let credential = res["credential"].as_str().unwrap().to_owned();
    let pc_link_key = from_hex::<32>(res["pc_link_key"].as_str().unwrap()).unwrap();
    let secret = LinkSecret::from_hex(res["link_secret"].as_str().unwrap()).unwrap();

    // A person turns the link and this phone's remote access on.
    let (status, res) = server
        .tray(
            "PATCH",
            &format!("/v1/phones/{phone_id}"),
            Some(json!({"remote": true})),
        )
        .await;
    assert_eq!(status, 200, "{res}");
    let (status, res) = server
        .tray("POST", "/v1/remote-link", Some(json!({"enabled": true})))
        .await;
    assert_eq!(
        (status, res["running"].clone()),
        (200, json!(true)),
        "{res}"
    );

    // The phone's library: no STUN on loopback, the shared DHT.
    let rendezvous: Arc<dyn Rendezvous> = Arc::new(Shared(dht.clone()));
    let config = LinkConfig {
        pc_link_key,
        phone_key: key,
        secret,
        stun_servers: Vec::new(),
    };
    let link = tokio::task::spawn_blocking(move || {
        let mut options = Options::new(rendezvous);
        options.accept_address = |_| true;
        options.stun_wait = Duration::from_millis(200);
        Link::start(config, options).unwrap()
    })
    .await
    .unwrap();
    let watcher = link.watcher();
    let state = tokio::task::spawn_blocking(move || {
        watcher.wait(Duration::from_secs(30), |s| {
            matches!(s, LinkState::Connected(_) | LinkState::Unreachable)
        })
    })
    .await
    .unwrap();
    assert!(matches!(state, LinkState::Connected(_)), "{state:?}");

    // The app's pinned HTTPS through the library's local port, token first.
    let mut tcp = TcpStream::connect(("127.0.0.1", link.port()))
        .await
        .unwrap();
    tcp.write_all(link.token().bytes()).await.unwrap();
    let mut tls = TlsConnector::from(Arc::new(pinned_tls(&phone.fingerprint)))
        .connect(ServerName::try_from("refab-server").unwrap(), tcp)
        .await
        .expect("the pinned handshake over the link");
    let (status, res) = http(&mut tls, "/v1/printers", &credential).await;
    assert_eq!(status, 200, "{res}");
    let (status, me) = http(&mut tls, "/v1/me", &credential).await;
    assert_eq!((status, me["phone_id"].clone()), (200, json!(phone_id)));

    let (_, status) = server.tray("GET", "/v1/remote-link", None).await;
    assert_eq!(status["phones_connected"], 1, "{status}");
    // The tray was told, once.
    let notes = server.notifications.lock().unwrap().clone();
    let told: Vec<_> = notes
        .iter()
        .filter(|n| n["kind"] == "remote_connected")
        .collect();
    assert_eq!(told.len(), 1, "{notes:?}");
    assert_eq!(
        told[0]["title"],
        "Pixel 8 connected from outside your network"
    );

    drop(tls);
    tokio::task::spawn_blocking(move || link.stop())
        .await
        .unwrap();
    server.stop().await;
    let _ = std::fs::remove_dir_all(&dir);
}
