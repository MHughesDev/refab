//! Addresses the production transports refuse (ADR-0045). The tests that
//! need real sockets (redirects, captured logs) are the crate's unit tests
//! in `src/socket_tests.rs`, where loopback is accepted for testing only.

use refab_driver::transport::Request;
use refab_driver::{PrinterDriver, RequestTransport, TokioClock};
use refab_driver_octoprint::address::{AddressError, BaseUrl};
use refab_driver_octoprint::http::HttpTransport;
use refab_driver_octoprint::{ApiKey, ERROR_ADDRESS_NOT_ALLOWED, OctoPrintConfig, OctoPrintDriver};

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
        "http://127.0.0.1:5000",
        "http://[::1]",
        "http://224.0.0.251",
        "http://169.254.169.254",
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

/// A name is resolved by the driver and every address checked: `localhost`
/// is loopback, so nothing is sent, and the error is `address_not_allowed`.
#[tokio::test]
async fn a_name_resolving_to_loopback_is_refused() {
    let http = HttpTransport::new(BaseUrl::parse("http://localhost:5000").unwrap()).unwrap();
    let err = http.send(Request::get("/api/version")).await.unwrap_err();
    assert!(err.to_string().contains(ERROR_ADDRESS_NOT_ALLOWED), "{err}");

    let mut driver = OctoPrintDriver::for_address(
        "http://localhost:5000",
        ApiKey::new("K"),
        TokioClock::shared(),
        OctoPrintConfig::default(),
    )
    .unwrap();
    let err = driver.connect().await.unwrap_err();
    assert!(
        matches!(&err, refab_driver::DriverError::Printer { code, .. } if code == ERROR_ADDRESS_NOT_ALLOWED),
        "{err}"
    );
    let err = OctoPrintDriver::identify_address(
        "http://localhost:5000",
        TokioClock::shared(),
        std::time::Duration::from_secs(2),
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains(ERROR_ADDRESS_NOT_ALLOWED), "{err}");
}
