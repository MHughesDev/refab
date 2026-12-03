//! The production transports on real sockets on 127.0.0.1, against the
//! fake OctoPrint. Unit tests of this crate, because only here (`cfg(test)`)
//! is loopback accepted by the address rules (ADR-0045 refuses it).

#[path = "../tests/common/mod.rs"]
mod common;

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::StreamExt;
use refab_driver::transport::{Request, Response};
use refab_driver::{
    Heater, LocalJob, MessageTransport, PrinterDriver, PrinterEvent, PrinterState,
    RequestTransport, TokioClock, TransportError,
};

use crate::address::BaseUrl;
use crate::http::HttpTransport;
use crate::push::PushSocketTransport;
use crate::sim::{FakeConfig, FakeOctoPrint, fixtures};
use crate::{API_KEY_HEADER, ApiKey, OctoPrintConfig, OctoPrintDriver};

const KEY: &str = "REALSOCKETTESTKEY00000000000000";

/// Required name (M2-03): a `3xx` is an error; the target of the redirect
/// gets no connection, so the API key goes nowhere else.
#[tokio::test]
async fn octoprint_never_follows_redirects_on_real_sockets() {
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
            matches!(&err, TransportError::Protocol(m) if m.starts_with("redirect")),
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

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Capture {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

async fn wait_for(
    events: &mut futures::stream::BoxStream<'static, PrinterEvent>,
    pred: impl Fn(&PrinterEvent) -> bool,
) {
    let fut = async {
        while let Some(ev) = events.next().await {
            if pred(&ev) {
                return;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(20), fut)
        .await
        .expect("event in time");
}

/// Required name (M2-03).
#[tokio::test]
async fn octoprint_api_key_never_in_debug_or_logs() {
    let capture = Capture::default();
    let writer = capture.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    tracing_log::LogTracer::init().unwrap();

    let key = "S3CRETAPIKEY0123456789ABCDEFAPIK".to_owned();
    let login: serde_json::Value = serde_json::from_str(fixtures::LOGIN).unwrap();
    let session = login["session"].as_str().unwrap().to_owned();

    let (fake, http, push) = FakeOctoPrint::start(FakeConfig {
        api_key: key.clone(),
        ..FakeConfig::default()
    });
    let server = common::serve(common::fake_handler(http), Some(push)).await;
    let api_key = ApiKey::new(key.clone());
    let mut driver = OctoPrintDriver::for_address(
        &server.url(),
        api_key.clone(),
        TokioClock::shared(),
        OctoPrintConfig {
            poll_interval: Duration::from_millis(100),
            ..OctoPrintConfig::default()
        },
    )
    .unwrap();
    let mut events = driver.events();

    // Everything the driver does on the wire.
    driver.connect().await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(fake.push_clients(), 1, "the push socket authenticated");
    let caps = driver.detect(&|q: &str| q == "M115").await.unwrap();
    assert_eq!(caps.detected.machine_type.as_deref(), Some("Ender-3"));
    driver
        .set_temperature(Heater::Nozzle(0), 0.0)
        .await
        .unwrap();
    let path = common::gcode_file("secrets", 200);
    let job = driver
        .prepare_job(&LocalJob {
            job_id: "secrets".into(),
            name: "secrets.gcode".into(),
            path,
        })
        .await
        .unwrap();
    driver.start_job(&job).await.unwrap();
    wait_for(&mut events, |e| {
        *e == PrinterEvent::State(PrinterState::Printing)
    })
    .await;
    driver.pause().await.unwrap();
    wait_for(&mut events, |e| {
        *e == PrinterEvent::State(PrinterState::Paused)
    })
    .await;
    driver.resume().await.unwrap();
    driver.cancel().await.unwrap();
    wait_for(&mut events, |e| {
        *e == PrinterEvent::State(PrinterState::Idle)
    })
    .await;
    driver.emergency_stop().await.unwrap();

    // Logged on purpose, the secrets still do not show.
    tracing::info!(?driver, ?api_key, "driver");
    tracing::trace!(?api_key, "trace");
    log::info!("api key through log: {api_key:?}");
    let debug_outputs = [
        format!("{driver:?}"),
        format!("{api_key:?}"),
        format!("{caps:?}"),
    ];
    driver.disconnect().await.unwrap();
    drop(driver);

    let logs = capture.text();
    assert!(
        logs.contains("api key through log"),
        "log records are captured"
    );
    assert!(logs.contains("<redacted>"), "tracing records are captured");
    for secret in [key.as_str(), session.as_str()] {
        assert!(!logs.contains(secret), "secret in the logs:\n{logs}");
        for d in &debug_outputs {
            assert!(!d.contains(secret), "secret in Debug output: {d}");
        }
    }
    // The fake did see the key on every request (it went over the wire).
    assert!(fake.requests().iter().all(|r| r.key_ok));
}
