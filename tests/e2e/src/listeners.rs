//! `e2e_no_public_listener`: the server's real configuration and the
//! unmodified `listen::run` (not the test seam), checked against what the
//! operating system says is listening.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::time::Duration;

use refab_api::app_config::AppConfig;
use refab_api::listen::{self, ServerOptions};
use refab_api::supervise::HubWithNotifications;
use tokio::sync::oneshot;

use crate::{TempDir, free_port, wait_for};

/// Every TCP socket listening on `port` (Linux: `/proc/net/tcp{,6}`), or
/// `None` where that is not available.
pub fn listening_on(port: u16) -> Option<Vec<IpAddr>> {
    let v4 = std::fs::read_to_string("/proc/net/tcp").ok()?;
    let v6 = std::fs::read_to_string("/proc/net/tcp6").unwrap_or_default();
    let mut found = Vec::new();
    for (text, wide) in [(v4, false), (v6, true)] {
        for line in text.lines().skip(1) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() < 4 || cols[3] != "0A" {
                continue; // not LISTEN
            }
            let Some((ip, p)) = cols[1].split_once(':') else {
                continue;
            };
            if u16::from_str_radix(p, 16).ok() != Some(port) {
                continue;
            }
            found.push(parse_proc_ip(ip, wide)?);
        }
    }
    Some(found)
}

/// `/proc/net/tcp` prints each 32-bit word of the address as a host-order
/// number; its bytes in memory are the address in network order.
fn parse_proc_ip(hex: &str, wide: bool) -> Option<IpAddr> {
    let words: Vec<u32> = (0..hex.len() / 8)
        .map(|i| u32::from_str_radix(&hex[i * 8..i * 8 + 8], 16))
        .collect::<Result<_, _>>()
        .ok()?;
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_ne_bytes()).collect();
    if wide {
        let b: [u8; 16] = bytes.try_into().ok()?;
        Some(IpAddr::V6(Ipv6Addr::from(b)))
    } else {
        let b: [u8; 4] = bytes.try_into().ok()?;
        Some(IpAddr::V4(Ipv4Addr::from(b)))
    }
}

/// This machine's private-network address, if it has one: the source
/// address the kernel picks for a private destination. Connecting a UDP
/// socket sends nothing.
pub fn private_address() -> Option<IpAddr> {
    for target in ["192.168.1.1:9", "10.0.0.1:9", "172.16.0.1:9"] {
        let Ok(socket) = UdpSocket::bind("0.0.0.0:0") else {
            continue;
        };
        if socket.connect(target).is_ok()
            && let Ok(local) = socket.local_addr()
            && listen::lan_allowed(local.ip())
        {
            return Some(local.ip());
        }
    }
    None
}

/// A running server process from `listen::run`, on `config` and `lan_addr`.
struct Running {
    stop: oneshot::Sender<()>,
    task: tokio::task::JoinHandle<Result<(), String>>,
    _dir: TempDir,
}

/// Start the real server as `refab-api serve` does (`build_server`, then
/// `listen::run`), unsupervised; `Err` if it refuses to start.
async fn serve(port: u16, lan_addr: Option<SocketAddr>) -> Result<Running, String> {
    let dir = TempDir::new("listen");
    let path = dir.path().display().to_string();
    let listen = format!("127.0.0.1:{port}");
    let config = AppConfig::from_lookup(&|name| match name {
        "REFAB_DATA_DIR" => Some(path.clone()),
        "REFAB_LISTEN_ADDR" => Some(listen.clone()),
        _ => None,
    })?;
    let (state, hub) = refab_api::build_server(&config).await?;
    let opts = ServerOptions {
        lan_addr,
        supervised: false,
        token_keys: hub.clone(),
        bridge_codes: std::sync::Arc::new(HubWithNotifications {
            hub: hub.clone(),
            notifier: state.notifier.clone(),
        }),
    };
    let (stop, stopped) = oneshot::channel::<()>();
    let task = tokio::spawn(async move {
        listen::run(
            &config,
            state,
            hub,
            opts,
            tokio::io::empty(),
            tokio::io::sink(),
            async {
                let _ = stopped.await;
            },
        )
        .await
    });
    // Listening, or refused?
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if task.is_finished() {
            return Err(task
                .await
                .map_err(|e| e.to_string())?
                .err()
                .unwrap_or_default());
        }
        if tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_ok()
        {
            return Ok(Running {
                stop,
                task,
                _dir: dir,
            });
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the server never listened"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

impl Running {
    async fn stop(self) {
        let _ = self.stop.send(());
        let res = tokio::time::timeout(Duration::from_secs(10), self.task)
            .await
            .expect("the server stops");
        assert_eq!(res.expect("no panic"), Ok(()));
    }
}

/// The whole check (see the test's doc comment).
pub async fn no_public_listener() {
    // The configuration refuses a public or all-interfaces address.
    for bad in [
        "0.0.0.0:47100",
        "[::]:47100",
        "203.0.113.7:47100",
        "8.8.8.8:47100",
        "169.254.10.1:47100",
        "100.64.0.1:47100",
        "[2001:db8::1]:47100",
        "[fe80::1]:47100",
        "[::ffff:8.8.8.8]:47100",
    ] {
        let lookup = |name: &str| (name == "REFAB_LISTEN_ADDR").then(|| bad.to_owned());
        assert!(
            AppConfig::from_lookup(&lookup).is_err(),
            "REFAB_LISTEN_ADDR={bad} must be refused"
        );
        let lookup = |name: &str| (name == "REFAB_LAN_ADDR").then(|| bad.to_owned());
        let err = listen::lan_addr_from_lookup(&lookup).expect_err(bad);
        assert!(err.contains("refusing"), "REFAB_LAN_ADDR={bad}: {err}");
    }
    // Loopback is never the phones' listener either.
    for bad in ["127.0.0.1:47101", "[::1]:47101", "not an address"] {
        let lookup = |name: &str| (name == "REFAB_LAN_ADDR").then(|| bad.to_owned());
        assert!(listen::lan_addr_from_lookup(&lookup).is_err(), "{bad}");
    }
    // The defaults: loopback only, no local-network listener.
    let config = AppConfig::from_lookup(&|_| None).unwrap();
    assert_eq!(
        config.listen_addr,
        SocketAddr::from(([127, 0, 0, 1], refab_api::app_config::DEFAULT_PORT))
    );
    assert_eq!(listen::lan_addr_from_lookup(&|_| None), Ok(None));
    for good in [
        "192.168.1.20:47101",
        "10.1.2.3:47101",
        "172.20.0.5:47101",
        "[fd00::5]:47101",
    ] {
        let lookup = |name: &str| (name == "REFAB_LAN_ADDR").then(|| good.to_owned());
        assert_eq!(
            listen::lan_addr_from_lookup(&lookup),
            Ok(Some(good.parse().unwrap())),
            "{good}"
        );
    }

    // The real server refuses to start with all interfaces or a public
    // address for phones, and leaves nothing listening.
    for bad in ["0.0.0.0", "::", "203.0.113.7", "8.8.8.8"] {
        let port = free_port();
        let lan_port = free_port();
        let lan: SocketAddr = SocketAddr::new(bad.parse().unwrap(), lan_port);
        let err = serve(port, Some(lan))
            .await
            .err()
            .unwrap_or_else(|| panic!("the server started with REFAB_LAN_ADDR={lan}"));
        assert!(err.contains("refusing"), "{lan}: {err}");
        if let Some(found) = listening_on(lan_port) {
            assert!(found.is_empty(), "{lan}: something listens: {found:?}");
        }
        wait_for(
            "the loopback port to be released",
            Duration::from_secs(5),
            || async {
                listening_on(port)
                    .is_none_or(|f| f.is_empty())
                    .then_some(())
            },
        )
        .await;
    }

    // Without REFAB_LAN_ADDR: exactly one listener, on 127.0.0.1.
    let port = free_port();
    let server = serve(port, None).await.expect("the server starts");
    if let Some(found) = listening_on(port) {
        assert_eq!(
            found,
            [IpAddr::V4(Ipv4Addr::LOCALHOST)],
            "listeners on {port}"
        );
    }
    server.stop().await;

    // With a private address of this machine: loopback for the tray and the
    // bridge, that address for phones, nothing else.
    match private_address() {
        Some(ip) => {
            let port = free_port();
            let lan_port = free_port();
            let server = serve(port, Some(SocketAddr::new(ip, lan_port)))
                .await
                .expect("the server starts on a private address");
            if let Some(found) = listening_on(port) {
                assert_eq!(found, [IpAddr::V4(Ipv4Addr::LOCALHOST)]);
            }
            if let Some(found) = listening_on(lan_port) {
                assert_eq!(found, [ip], "the phones' listener");
            }
            server.stop().await;
        }
        None => eprintln!(
            "e2e_no_public_listener: this machine has no private-network address; \
             the private-address listener was not exercised"
        ),
    }
}
