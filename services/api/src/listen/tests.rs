//! The listeners (CLAUDE.md rule 4; safety policy, "Two listeners"): where
//! they may bind, what the local-network one serves, the certificate, and
//! the whole server process over real sockets and TLS.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::http::{Method, StatusCode};
use axum::routing::{any, get};
use refab_protocol::{PairingCode, Timestamp, TokenKeySet};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

use super::testing::{TempDir, World, call};
use super::*;
use crate::auth::{hex, sha256};
use crate::secrets::MemorySecretStore;
use crate::supervise::stubs::{FixedCode, FixedKeys};

#[tokio::test]
async fn listener_refuses_public_interfaces() {
    let cert = ServerCert::generate().unwrap();
    let refused = [
        "0.0.0.0:47101",
        "[::]:47101",
        "8.8.8.8:47101",
        "203.0.113.7:47101",
        "[2001:db8::1]:47101",
        "[2001:4860:4860::8888]:47101",
        "169.254.10.1:47101",
        "[fe80::1]:47101",
        "100.64.0.1:47101",
        "100.127.255.254:47101",
        "172.32.0.1:47101",
        "255.255.255.255:47101",
        "224.0.0.1:47101",
        "127.0.0.1:47101",
        "[::1]:47101",
        "[::ffff:127.0.0.1]:47101",
        "[::ffff:8.8.8.8]:47101",
        "[::ffff:0.0.0.0]:47101",
    ];
    for bad in refused {
        let addr: SocketAddr = bad.parse().unwrap();
        assert!(!lan_allowed(addr.ip()), "{bad}");
        let err = check_lan_addr(addr).expect_err(bad);
        assert!(err.starts_with("refusing to listen"), "{bad}: {err}");
        let err = bind_lan(addr, &cert, Default::default())
            .await
            .err()
            .expect(bad);
        assert!(err.starts_with("refusing to listen"), "{bad}: {err}");
        let lookup = |name: &str| (name == "REFAB_LAN_ADDR").then(|| bad.to_owned());
        assert!(
            lan_addr_from_lookup(&lookup).is_err(),
            "{bad} from the environment"
        );
    }
    for ok in [
        "10.1.2.3:47101",
        "172.16.0.10:47101",
        "172.31.255.1:47101",
        "192.168.1.20:47101",
        "[fd12:3456::1]:47101",
        "[::ffff:192.168.1.20]:47101",
    ] {
        let addr: SocketAddr = ok.parse().unwrap();
        assert_eq!(check_lan_addr(addr), Ok(addr), "{ok}");
        let lookup = |name: &str| (name == "REFAB_LAN_ADDR").then(|| format!(" {ok} "));
        assert_eq!(lan_addr_from_lookup(&lookup), Ok(Some(addr)));
    }
    // Unset or blank: no local-network listener. Not an address: refused.
    assert_eq!(lan_addr_from_lookup(&|_| None), Ok(None));
    assert_eq!(lan_addr_from_lookup(&|_| Some("  ".into())), Ok(None));
    assert!(lan_addr_from_lookup(&|_| Some("pc.local:47101".into())).is_err());

    // The loopback listener is always on loopback, whatever REFAB_LISTEN_ADDR
    // names, and the public addresses stay refused there too.
    assert_eq!(
        loopback_addr("192.168.1.20:47100".parse().unwrap()),
        "127.0.0.1:47100".parse().unwrap()
    );
    assert_eq!(
        loopback_addr("[::1]:5".parse().unwrap()),
        "[::1]:5".parse().unwrap()
    );
    for bad in ["0.0.0.0:0", "[::]:0", "8.8.8.8:0"] {
        assert!(crate::listen(bad.parse().unwrap()).await.is_err(), "{bad}");
    }
    let l = bind_loopback("192.168.1.20:0".parse().unwrap())
        .await
        .unwrap();
    assert!(l.local_addr().unwrap().ip().is_loopback());
}

/// The local-network listener serves `/healthz` and `/v1/…` only: never the
/// hub, the MCP endpoint or the bridge's file downloads, whatever routes are
/// added (stand-ins for M1-08's and M1-13's here).
#[tokio::test]
async fn mcp_and_hub_not_served_on_lan() {
    for (path, on_lan) in [
        ("/healthz", true),
        ("/v1/me", true),
        ("/v1/pairing/claim", true),
        ("/v1/printers/prn_1", true),
        ("/hub", false),
        ("/devices/pair", false),
        ("/devices/challenge", false),
        ("/mcp", false),
        ("/v1/mcp", false),
        ("/v1/mcp/x", false),
        ("/v1/bridge-files/fil_1", false),
        ("/v1/uploads/00ff", false),
        ("/", false),
        ("/v1", false),
        ("/healthz/x", false),
    ] {
        assert_eq!(served_on_lan(path), on_lan, "{path}");
    }

    let w = World::new().await;
    let stand_ins = || {
        axum::Router::new()
            .route("/hub", any(|| async { "hub" }))
            .route("/devices/pair", any(|| async { "pair" }))
            .route("/mcp", any(|| async { "mcp" }))
            .route("/v1/mcp", any(|| async { "mcp" }))
            .route("/v1/plain", get(|| async { "plain" }))
    };
    let mut state = w.app.clone();
    state.verifier = Arc::new(crate::auth::ListenerVerifier::new(
        Side::Lan,
        w.creds.clone(),
    ));
    let with = |side: Side| {
        for_side(
            side,
            crate::http::router(state.clone()).merge(stand_ins()),
            w.pairing.clone(),
        )
        .layer(axum::extract::connect_info::MockConnectInfo(
            "192.168.1.50:1".parse::<SocketAddr>().unwrap(),
        ))
    };
    let lan = with(Side::Lan);
    let loopback = with(Side::Loopback);
    let (_, phone) = w.pair_phone("Pixel").await;
    for path in ["/hub", "/devices/pair", "/mcp", "/v1/mcp"] {
        for method in [Method::GET, Method::POST] {
            let (status, _) = call(&lan, method.clone(), path, Some(&phone), None).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method} {path} on the LAN");
            let (status, _) = call(&loopback, method.clone(), path, None, None).await;
            assert_eq!(status, StatusCode::OK, "{method} {path} on loopback");
        }
    }
    let (status, _) = call(&lan, Method::GET, "/v1/plain", None, None).await;
    assert_eq!(status, StatusCode::OK, "other /v1 routes are served");
    // The bridge's file downloads: not on the LAN even with a signature.
    let path = "/v1/bridge-files/fil_01ABCDEFGHJKMNPQRSTVWXYZ01?exp=1&sig=00";
    let (status, _) = call(&w.lan, Method::GET, path, Some(&phone), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = call(&w.loopback, Method::GET, path, None, None).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "on loopback the signature decides"
    );
}

/// An agent's one-time upload URL (`upload_file`) is served on loopback
/// only, once: never on the local network, even with a phone credential.
#[tokio::test]
async fn upload_url_served_on_loopback_only() {
    let w = World::new().await;
    let (agent, _token) = w.grant(json!(["view", "design"])).await;
    let mut tx = w.app.db.read().await.unwrap();
    let grant = crate::grants::get(&mut tx, &agent).await.unwrap().unwrap();
    tx.rollback().await.unwrap();
    let who = crate::principal::Principal::Agent(grant.principal());
    let req = crate::files::NewFile {
        kind: crate::files::FileKind::Gcode,
        name: "cube.gcode".into(),
        content_type: None,
    };
    let up = crate::files::create_upload(&w.app, &who, &req)
        .await
        .unwrap();
    let path = up
        .url
        .expose()
        .trim_start_matches("http://127.0.0.1:47100")
        .to_owned();
    assert!(path.starts_with("/v1/uploads/"), "{path}");
    let (_, phone) = w.pair_phone("Pixel").await;
    let body = Some(json!("G28"));
    let (status, _) = call(&w.lan, Method::PUT, &path, Some(&phone), body.clone()).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "never on the LAN");
    let (status, res) = call(&w.loopback, Method::PUT, &path, None, body.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{res}");
    assert_eq!(res["file"]["file_id"], json!(up.file_id));
    let (status, res) = call(&w.loopback, Method::PUT, &path, None, body).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{res}");
    assert_eq!(res["error"]["code"], "invalid_upload");
}

/// On the local network, a client without a phone credential gets `401`
/// and nothing else on every route, `/healthz` included; only the pairing
/// request is answered.
#[tokio::test]
async fn unpaired_client_gets_nothing_on_lan() {
    let w = World::new().await;
    let (_, agent) = w.grant(json!(["view"])).await;
    let routes: Vec<(Method, &str, Option<Value>)> = vec![
        (Method::GET, "/healthz", None),
        (Method::GET, "/v1/me", None),
        (Method::GET, "/v1/printers", None),
        (Method::GET, "/v1/devices", None),
        (Method::GET, "/v1/grants", None),
        (Method::GET, "/v1/activity", None),
        (Method::GET, "/v1/settings/install", None),
        (Method::GET, "/v1/secrets", None),
        (Method::GET, "/v1/phones", None),
        (Method::POST, "/v1/pairing/qr", None),
        (Method::POST, "/v1/kill-switch", None),
        (
            Method::POST,
            "/v1/grants",
            Some(json!({"name": "x", "scopes": ["view"]})),
        ),
        (
            Method::PATCH,
            "/v1/settings/install",
            Some(json!({"set": {"units": "in"}})),
        ),
    ];
    let removed = {
        let (id, cred) = w.pair_phone("Gone").await;
        w.pairing.phones().remove(&id).await.unwrap();
        cred
    };
    let fake_phone = format!("rfp.pho_x.{}", "0".repeat(64));
    for (method, path, body) in &routes {
        for token in [
            None,
            Some(""),
            Some("nonsense"),
            Some(w.tray()),
            Some(agent.as_str()),
            Some(removed.as_str()),
            Some(fake_phone.as_str()),
        ] {
            let (status, res) = call(&w.lan, method.clone(), path, token, body.clone()).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {path}: {res}");
            assert_eq!(
                res.as_object().unwrap().keys().collect::<Vec<_>>(),
                ["error"],
                "{method} {path} answered more than an error: {res}"
            );
        }
    }
    // The pairing request is answered, without data.
    let (status, res) = call(
        &w.lan,
        Method::POST,
        "/v1/pairing/claim",
        None,
        Some(json!({"code": "0".repeat(32), "name": "x"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(res.as_object().unwrap().len(), 1);
}

#[tokio::test]
async fn certificate_kept_across_restarts() {
    let secrets = MemorySecretStore::default();
    let first = ServerCert::load_or_create(&secrets).await.unwrap();
    let again = ServerCert::load_or_create(&secrets).await.unwrap();
    assert_eq!(first.fingerprint(), again.fingerprint());
    assert_eq!(first.fingerprint(), hex(&sha256(first.der())));
    assert_eq!(first.fingerprint().len(), 64);
    let other = ServerCert::generate().unwrap();
    assert_ne!(other.fingerprint(), first.fingerprint());
    // The key is in the store with the certificate, never elsewhere.
    let stored = crate::secrets::SecretStore::get(
        &secrets,
        &crate::secrets::SecretName::new(crate::secrets::SecretName::TLS_KEY).unwrap(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(stored.expose().contains("key_pkcs8"));
    assert!(!format!("{first:?}").contains("key"), "Debug hides the key");
}

// --- The whole server over real sockets --------------------------------------

/// The phone's check: accept the server only if its certificate's SHA-256
/// is the pinned fingerprint.
#[derive(Debug)]
pub(crate) struct Pinned {
    pub(crate) fingerprint: String,
    pub(crate) provider: Arc<rustls::crypto::CryptoProvider>,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if hex(&sha256(end_entity)) == self.fingerprint {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General(
                "certificate fingerprint mismatch".into(),
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

async fn tls_connect(
    addr: SocketAddr,
    fingerprint: &str,
) -> std::io::Result<tokio_rustls::client::TlsStream<TcpStream>> {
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
    let tcp = TcpStream::connect(addr).await?;
    TlsConnector::from(Arc::new(config))
        .connect(ServerName::try_from("refab-server").unwrap(), tcp)
        .await
}

/// One HTTP/1.1 request on an open connection (kept alive).
pub(crate) async fn http<S: AsyncRead + AsyncWrite + Unpin>(
    s: &mut S,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> std::io::Result<(u16, Value)> {
    let body = body.map(|b| b.to_string()).unwrap_or_default();
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: refab\r\nContent-Length: {}\r\n",
        body.len()
    );
    if !body.is_empty() {
        req.push_str("Content-Type: application/json\r\n");
    }
    if let Some(t) = token {
        req.push_str(&format!("Authorization: Bearer {t}\r\n"));
    }
    req.push_str("\r\n");
    req.push_str(&body);
    s.write_all(req.as_bytes()).await?;
    s.flush().await?;
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut b = [0u8; 1];
        if s.read(&mut b).await? == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        head.push(b[0]);
    }
    let head = String::from_utf8_lossy(&head).to_ascii_lowercase();
    let status: u16 = head[9..12].parse().unwrap();
    let len: usize = head
        .lines()
        .find_map(|l| l.strip_prefix("content-length:"))
        .map_or(0, |v| v.trim().parse().unwrap());
    let mut body = vec![0u8; len];
    s.read_exact(&mut body).await?;
    Ok((status, serde_json::from_slice(&body).unwrap_or(Value::Null)))
}

struct Running {
    ready: Value,
    tray_in: tokio::io::DuplexStream,
    out: tokio::io::Lines<BufReader<tokio::io::DuplexStream>>,
    task: tokio::task::JoinHandle<Result<(), String>>,
    _dir: TempDir,
}

impl Running {
    async fn start() -> Running {
        let dir = TempDir::new("m116-run");
        let config = AppConfig {
            data_dir: dir.0.clone(),
            listen_addr: "127.0.0.1:0".parse().unwrap(),
        };
        let state = crate::build_state(&config).await.unwrap();
        // The local-network listener on loopback here (a test machine has no
        // known private address); the address check is tested above.
        let bound = bind_all(&config, state, Some("127.0.0.1:0".parse().unwrap()), false)
            .await
            .unwrap();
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
        let line = tokio::time::timeout(Duration::from_secs(10), out.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        Running {
            ready: serde_json::from_str(&line).unwrap(),
            tray_in,
            out,
            task,
            _dir: dir,
        }
    }

    fn addr(&self, which: &str) -> SocketAddr {
        self.ready[which]["addr"].as_str().unwrap().parse().unwrap()
    }

    fn tray(&self) -> String {
        self.ready["tray_credential"].as_str().unwrap().to_owned()
    }

    async fn loopback(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let mut tcp = TcpStream::connect(self.addr("loopback")).await.unwrap();
        http(&mut tcp, method, path, Some(&self.tray()), body)
            .await
            .unwrap()
    }
}

/// The QR code's `f` is the fingerprint of the certificate the LAN listener
/// presents, and what `ready` reports; a phone pinning it connects, one
/// pinning anything else does not. Then the phone pairs over HTTPS, and
/// removing it closes its open connection at once.
#[tokio::test]
async fn certificate_fingerprint_matches_qr() {
    let mut s = Running::start().await;
    assert_eq!(s.ready["type"], "ready");
    assert_eq!(s.ready["v"], 1);
    assert_eq!(s.ready["token_keys"]["keys"][0]["kid"], "k1");
    let fingerprint = s.ready["cert_fingerprint"].as_str().unwrap().to_owned();
    assert!(s.tray().starts_with("rft."));

    let (status, qr) = s.loopback("POST", "/v1/pairing/qr", None).await;
    assert_eq!(status, 200, "{qr}");
    let (addr, code, f) = crate::pairing::parse_payload(qr["payload"].as_str().unwrap()).unwrap();
    assert_eq!(addr, s.addr("lan"));
    assert_eq!(f, fingerprint, "the QR code and ready agree");

    // A phone pinning another fingerprint never gets a connection.
    assert!(tls_connect(addr, &"0".repeat(64)).await.is_err());
    // Pinning the QR's fingerprint: the handshake checks the real
    // certificate's SHA-256 against it.
    let mut tls = tls_connect(addr, &f).await.expect("pinned handshake");
    let presented = tls.get_ref().1.peer_certificates().unwrap()[0].to_vec();
    assert_eq!(hex(&sha256(&presented)), f);

    // Plain HTTP to the LAN listener gets no answer.
    let mut plain = TcpStream::connect(addr).await.unwrap();
    assert!(
        http(&mut plain, "GET", "/healthz", None, None)
            .await
            .is_err()
    );

    let (status, res) = http(
        &mut tls,
        "POST",
        "/v1/pairing/claim",
        None,
        Some(json!({"code": code, "name": "Pixel 8"})),
    )
    .await
    .unwrap();
    assert_eq!(status, 201, "{res}");
    let phone_id = res["phone_id"].as_str().unwrap().to_owned();
    let cred = res["credential"].as_str().unwrap().to_owned();
    let (status, me) = http(&mut tls, "GET", "/v1/me", Some(&cred), None)
        .await
        .unwrap();
    assert_eq!((status, me["phone_id"].clone()), (200, json!(phone_id)));
    // The tray's credential is refused on the LAN, the phone's on loopback.
    let (status, _) = http(&mut tls, "GET", "/v1/me", Some(&s.tray()), None)
        .await
        .unwrap();
    assert_eq!(status, 401);
    let mut tcp = TcpStream::connect(s.addr("loopback")).await.unwrap();
    let (status, _) = http(&mut tcp, "GET", "/v1/me", Some(&cred), None)
        .await
        .unwrap();
    assert_eq!(status, 401);

    // Removing the phone closes its open connection at once...
    let (status, _) = s
        .loopback("DELETE", &format!("/v1/phones/{phone_id}"), None)
        .await;
    assert_eq!(status, 204);
    let mut buf = [0u8; 16];
    let read = tokio::time::timeout(Duration::from_secs(5), tls.read(&mut buf))
        .await
        .expect("the connection is closed, not left open");
    assert!(matches!(read, Ok(0) | Err(_)), "{read:?}");
    // ...and a new one is refused.
    let mut again = tls_connect(addr, &f).await.unwrap();
    let (status, _) = http(&mut again, "GET", "/v1/me", Some(&cred), None)
        .await
        .unwrap();
    assert_eq!(status, 401);

    // The supervision channel answers, then shutdown stops the server and
    // nothing else was written to its output.
    s.tray_in
        .write_all(b"{\"type\":\"bridge_pairing_code\",\"id\":\"1\"}\n")
        .await
        .unwrap();
    let line = s.out.next_line().await.unwrap().unwrap();
    let a: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(a["code"], "ABCD1234");
    s.tray_in
        .write_all(b"{\"type\":\"shutdown\"}\n")
        .await
        .unwrap();
    let done = tokio::time::timeout(Duration::from_secs(10), &mut s.task).await;
    assert!(matches!(done, Ok(Ok(Ok(())))), "{done:?}");
    assert_eq!(
        s.out.next_line().await.unwrap(),
        None,
        "nothing else on stdout"
    );
}

/// When the tray goes away (its end of the pipe closes), the server stops.
#[tokio::test]
async fn server_stops_when_the_tray_goes_away() {
    let s = Running::start().await;
    let (status, _) = s.loopback("GET", "/v1/me", None).await;
    assert_eq!(status, 200);
    let Running { tray_in, task, .. } = s;
    drop(tray_in);
    let done = tokio::time::timeout(Duration::from_secs(10), task).await;
    assert!(matches!(done, Ok(Ok(Ok(())))), "{done:?}");
}

/// With the real Device Hub wired in, as `run` does, the hub's routes are
/// still not served on the local network, even to a paired phone, while on
/// loopback they reach the hub (which then applies its own checks).
#[tokio::test]
async fn real_hub_routes_not_served_on_lan() {
    let w = World::new().await;
    let hub = crate::hub::Hub::start(&w.app).await.expect("hub starts");
    let (_, phone) = w.pair_phone("Pixel").await;
    let lan = app(
        Side::Lan,
        &w.app,
        Some(&hub),
        w.creds.clone(),
        w.pairing.clone(),
    )
    .layer(axum::extract::connect_info::MockConnectInfo(
        "192.168.1.50:1".parse::<SocketAddr>().unwrap(),
    ));
    let loopback = app(
        Side::Loopback,
        &w.app,
        Some(&hub),
        w.creds.clone(),
        w.pairing.clone(),
    )
    .layer(axum::extract::connect_info::MockConnectInfo(
        "127.0.0.1:1".parse::<SocketAddr>().unwrap(),
    ));
    for path in [
        refab_protocol::pairing::PAIR_PATH,
        refab_protocol::pairing::CHALLENGE_PATH,
        refab_protocol::pairing::SESSION_PATH,
        refab_protocol::pairing::HUB_PATH,
    ] {
        for method in [Method::GET, Method::POST] {
            let (status, _) = call(&lan, method.clone(), path, Some(&phone), None).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method} {path} on the LAN");
        }
    }
    // On loopback the pairing route exists: an empty body is a client
    // error from the hub, not a 404 from the listener.
    let (status, _) = call(
        &loopback,
        Method::POST,
        refab_protocol::pairing::PAIR_PATH,
        None,
        Some(json!({})),
    )
    .await;
    assert_ne!(
        status,
        StatusCode::NOT_FOUND,
        "pairing is served on loopback"
    );
}

/// At most a few TLS handshakes at once on the local-network listener
/// (`tls::MAX_HANDSHAKES`, 32): a connection over the cap is closed at
/// once, the ones holding a handshake stay, a finished handshake no longer
/// counts, and an ended one frees its place.
#[tokio::test]
async fn lan_handshakes_are_capped() {
    assert_eq!(tls::MAX_HANDSHAKES, 32);
    let cert = ServerCert::generate().unwrap();
    let f = cert.fingerprint().to_owned();
    let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let conns = Arc::new(conns::Connections::default());
    let mut lan =
        tls::LanListener::with_cap(tcp, cert.server_config().unwrap(), conns.clone(), 2).unwrap();
    let addr = axum::serve::Listener::local_addr(&lan).unwrap();

    // Two clients that never send a ClientHello hold both handshakes.
    let mut a = TcpStream::connect(addr).await.unwrap();
    let mut b = TcpStream::connect(addr).await.unwrap();
    // A third is closed at once, without a handshake.
    let mut c = TcpStream::connect(addr).await.unwrap();
    let mut buf = [0u8; 16];
    let read = tokio::time::timeout(Duration::from_secs(5), c.read(&mut buf))
        .await
        .expect("the connection over the cap is closed at once");
    assert!(matches!(read, Ok(0) | Err(_)), "{read:?}");
    // The two holding a handshake are still open.
    for s in [&mut a, &mut b] {
        assert!(
            tokio::time::timeout(Duration::from_millis(300), s.read(&mut buf))
                .await
                .is_err(),
            "a connection within the cap is left to its handshake"
        );
    }
    // A full handshake is refused too while both places are taken.
    assert!(tls_connect(addr, &f).await.is_err());

    // One client goes away: its handshake ends and frees its place.
    drop(a);
    let mut done = None;
    for _ in 0..50 {
        if let Ok(tls) = tls_connect(addr, &f).await {
            done = Some(tls);
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let _done = done.expect("a freed place takes a new handshake");
    let (_, peer) = tokio::time::timeout(
        Duration::from_secs(5),
        axum::serve::Listener::accept(&mut lan),
    )
    .await
    .expect("the finished connection is handed on");
    assert_eq!(peer.ip(), addr.ip());
    // A finished handshake no longer counts: with `b` still silent there
    // is room for one more.
    let more = tls_connect(addr, &f).await;
    assert!(more.is_ok(), "{:?}", more.err());
    drop(b);
}

/// Reads the socket until it ends (closed, failed or a close frame).
async fn socket_end(
    ws: &mut tokio_tungstenite::WebSocketStream<tokio_rustls::client::TlsStream<TcpStream>>,
) {
    use futures_util::StreamExt;
    loop {
        match ws.next().await {
            Some(Ok(m)) if !m.is_close() => continue,
            _ => return,
        }
    }
}

/// Removing a phone closes its open app socket at once (safety policy,
/// "Pairing a phone"): the WebSocket on the local-network listener ends,
/// and the phone's credential opens no new one.
#[tokio::test]
async fn removing_a_phone_closes_its_app_socket() {
    use tokio_tungstenite::client_async;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;

    let s = Running::start().await;
    let fingerprint = s.ready["cert_fingerprint"].as_str().unwrap().to_owned();
    let (status, qr) = s.loopback("POST", "/v1/pairing/qr", None).await;
    assert_eq!(status, 200, "{qr}");
    let (addr, code, _) = crate::pairing::parse_payload(qr["payload"].as_str().unwrap()).unwrap();
    let mut tls = tls_connect(addr, &fingerprint).await.unwrap();
    let (status, res) = http(
        &mut tls,
        "POST",
        "/v1/pairing/claim",
        None,
        Some(json!({"code": code, "name": "Pixel 8"})),
    )
    .await
    .unwrap();
    assert_eq!(status, 201, "{res}");
    let phone_id = res["phone_id"].as_str().unwrap().to_owned();
    let cred = res["credential"].as_str().unwrap().to_owned();

    let open = async |cred: &str| {
        let mut req = "ws://refab-server/v1/app/socket"
            .into_client_request()
            .unwrap();
        req.headers_mut()
            .insert("authorization", format!("Bearer {cred}").parse().unwrap());
        let stream = tls_connect(addr, &fingerprint).await.unwrap();
        client_async(req, stream).await.map(|(ws, _)| ws)
    };
    let mut ws = open(&cred)
        .await
        .expect("the paired phone opens its socket");
    // The socket is open: nothing ends it on its own.
    assert!(
        tokio::time::timeout(Duration::from_millis(300), socket_end(&mut ws))
            .await
            .is_err(),
        "the socket stays open while the phone is paired"
    );

    let (status, _) = s
        .loopback("DELETE", &format!("/v1/phones/{phone_id}"), None)
        .await;
    assert_eq!(status, 204);
    tokio::time::timeout(Duration::from_secs(5), socket_end(&mut ws))
        .await
        .expect("the app socket is closed when its phone is removed");
    // The removed phone's credential opens no new socket.
    assert!(open(&cred).await.is_err());
}
