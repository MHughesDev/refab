//! The production transports on real sockets (127.0.0.1): addresses that
//! are refused, and redirects that are never followed.

mod common;

use std::sync::Arc;
use std::time::Duration;

use refab_driver::transport::{Request, Response};
use refab_driver::{MessageTransport, PrinterDriver, RequestTransport, TokioClock, TransportError};
use refab_driver_octoprint::address::{AddressError, BaseUrl};
use refab_driver_octoprint::http::HttpTransport;
use refab_driver_octoprint::push::PushSocketTransport;
use refab_driver_octoprint::{API_KEY_HEADER, ApiKey, OctoPrintConfig, OctoPrintDriver};

const KEY: &str = "REALSOCKETTESTKEY00000000000000";

/// Required name (M2-03): printers are never reached over the internet.
#[tokio::test]
async fn octoprint_refuses_a_public_address() {
    for url in [
        "http://8.8.8.8",
        "http://203.0.113.7:5000",
        "http://100.64.1.2",
        "http://169.254.10.10",
        "http://[2001:db8::1]",
        "http://[::ffff:1.1.1.1]",
        "http://0.0.0.0",
    ] {
        let r = OctoPrintDriver::for_address(
            url,
            ApiKey::new(KEY),
            TokioClock::shared(),
            OctoPrintConfig::default(),
        );
        assert!(
            matches!(r, Err(AddressError::NotLocal(_))),
            "{url} was not refused: {r:?}"
        );
    }
    for url in [
        "https://192.168.1.20",
        "ftp://192.168.1.20",
        "ws://10.0.0.2",
    ] {
        assert!(matches!(
            OctoPrintDriver::for_address(
                url,
                ApiKey::new(KEY),
                TokioClock::shared(),
                OctoPrintConfig::default()
            ),
            Err(AddressError::Scheme(_))
        ));
    }
    for url in [
        "http://192.168.1.20",
        "http://10.1.2.3:8080/octoprint",
        "http://127.0.0.1:5000",
        "http://[fd00::20]",
        "http://octopi.local",
    ] {
        assert!(
            OctoPrintDriver::for_address(
                url,
                ApiKey::new(KEY),
                TokioClock::shared(),
                OctoPrintConfig::default()
            )
            .is_ok(),
            "{url} was refused"
        );
    }
}

/// A name is checked when it is resolved: `localhost` is loopback, so the
/// request goes out (and finds nothing listening).
#[tokio::test]
async fn names_are_resolved_and_checked() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let http =
        HttpTransport::new(BaseUrl::parse(&format!("http://localhost:{port}")).unwrap()).unwrap();
    let err = http.send(Request::get("/api/version")).await.unwrap_err();
    assert!(matches!(err, TransportError::Unavailable(_)), "{err}");
}

/// Required name (M2-03): a `3xx` is an error; the target of the redirect
/// gets no connection, so the API key goes nowhere else.
#[tokio::test]
async fn octoprint_never_follows_redirects() {
    let elsewhere = common::serve(
        Arc::new(|_req| Box::pin(async { Response::new(200, b"{}".to_vec()) })),
        None,
    )
    .await;
    let target = format!("{}/api/version", elsewhere.url());
    let redirecting = common::serve(
        Arc::new(move |_req| {
            let target = target.clone();
            Box::pin(async move {
                let mut r = Response::new(302, Vec::new());
                r.headers.push(("Location".into(), target));
                r
            })
        }),
        None,
    )
    .await;

    // The transport.
    let http = HttpTransport::new(BaseUrl::parse(&redirecting.url()).unwrap()).unwrap();
    for code_path in ["/api/version", "/api/files/local"] {
        let err = http
            .send(Request::get(code_path).header(API_KEY_HEADER, KEY))
            .await
            .unwrap_err();
        assert!(
            matches!(&err, TransportError::Protocol(m) if m.contains("redirect")),
            "{err}"
        );
    }

    // The driver.
    let mut driver = OctoPrintDriver::for_address(
        &redirecting.url(),
        ApiKey::new(KEY),
        TokioClock::shared(),
        OctoPrintConfig::default(),
    )
    .unwrap();
    assert!(driver.connect().await.is_err());

    // The push socket's upgrade.
    let mut push = PushSocketTransport::new(
        BaseUrl::parse(&redirecting.url()).unwrap(),
        Duration::from_secs(5),
    );
    assert!(push.open().await.is_err());

    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(redirecting.accepted() >= 3);
    assert_eq!(elsewhere.accepted(), 0, "the redirect was followed");
}
