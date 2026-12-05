//! Where the server listens (CLAUDE.md rule 4, ADR-0028): loopback by
//! default, a private-network address if configured, never a public one.

mod common;

use std::net::SocketAddr;

use common::TempDir;
use refab_api::app_config::{AppConfig, DEFAULT_PORT, check_listen_addr};

fn config(vars: &[(&str, &str)]) -> Result<AppConfig, String> {
    let vars: Vec<(String, String)> = vars
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    AppConfig::from_lookup(&move |name| {
        vars.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone())
    })
}

#[tokio::test]
async fn binds_loopback_by_default() {
    let data = TempDir::new("bind");
    let dir = data.0.to_str().unwrap();
    let cfg = config(&[("REFAB_DATA_DIR", dir)]).unwrap();
    assert_eq!(
        cfg.listen_addr,
        format!("127.0.0.1:{DEFAULT_PORT}")
            .parse::<SocketAddr>()
            .unwrap()
    );
    assert!(cfg.listen_addr.ip().is_loopback());
    assert_eq!(
        cfg.loopback_url(),
        format!("http://127.0.0.1:{DEFAULT_PORT}")
    );
    // An empty setting is the default, not "every interface".
    let blank = config(&[("REFAB_DATA_DIR", dir), ("REFAB_LISTEN_ADDR", " ")]).unwrap();
    assert_eq!(blank.listen_addr, cfg.listen_addr);

    // The real server, on the default address's interface (any free port):
    // it serves, and only on loopback.
    let state = refab_api::build_state(&cfg).await.unwrap();
    let mut addr = cfg.listen_addr;
    addr.set_port(0);
    let listener = refab_api::listen(addr).await.unwrap();
    let bound = listener.local_addr().unwrap();
    assert!(bound.ip().is_loopback(), "{bound}");
    tokio::spawn(refab_api::serve(listener, state, std::future::pending()));
    let (status, _, _) = common::http_get(bound, "/healthz", None).await;
    assert_eq!(status, 401, "the server answers, and wants a credential");
}

#[tokio::test]
async fn refuses_public_bind() {
    let data = TempDir::new("bind_public");
    let dir = data.0.to_str().unwrap();
    for bad in [
        "0.0.0.0:47100",
        "[::]:47100",
        "8.8.8.8:47100",
        "1.1.1.1:80",
        "203.0.113.7:47100",
        "100.64.0.1:47100",
        "169.254.10.1:47100",
        "172.32.0.1:47100",
        "192.169.0.1:47100",
        "255.255.255.255:47100",
        "224.0.0.1:47100",
        "[2001:4860:4860::8888]:47100",
        "[fe80::1]:47100",
        "[::ffff:8.8.8.8]:47100",
        "[::ffff:0.0.0.0]:47100",
    ] {
        let addr: SocketAddr = bad.parse().unwrap();
        assert!(check_listen_addr(addr).is_err(), "{bad} accepted");
        assert!(
            config(&[("REFAB_DATA_DIR", dir), ("REFAB_LISTEN_ADDR", bad)]).is_err(),
            "{bad} accepted from the environment"
        );
        let err = refab_api::listen(addr).await.expect_err(bad);
        assert!(err.starts_with("refusing to listen"), "{bad}: {err}");
    }
    // Not an address at all.
    assert!(
        config(&[
            ("REFAB_DATA_DIR", dir),
            ("REFAB_LISTEN_ADDR", "example.com:80")
        ])
        .is_err()
    );

    // Loopback and private-network addresses are accepted.
    for ok in [
        "127.0.0.1:47100",
        "[::1]:47100",
        "10.1.2.3:47100",
        "172.16.0.10:47100",
        "172.31.255.1:47100",
        "192.168.1.20:47100",
        "[fd00::1]:47100",
        "[::ffff:192.168.1.20]:47100",
    ] {
        let addr: SocketAddr = ok.parse().unwrap();
        assert_eq!(check_listen_addr(addr), Ok(addr), "{ok}");
        let cfg = config(&[("REFAB_DATA_DIR", dir), ("REFAB_LISTEN_ADDR", ok)]).unwrap();
        assert_eq!(cfg.listen_addr, addr);
        assert!(
            cfg.loopback_url().starts_with("http://127.0.0.1:")
                || cfg.loopback_url().starts_with("http://[::1]:"),
            "the bridge's URL is always loopback: {}",
            cfg.loopback_url()
        );
    }
}
