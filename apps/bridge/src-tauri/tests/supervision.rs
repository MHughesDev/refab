//! The server supervisor against a fake server binary that speaks the
//! supervision channel (`supervision-channel.md`): start, `ready`, health
//! check with the tray credential, restart with backoff after a crash or a
//! hang, `shutdown` on quit; planned restarts (an update, phone access)
//! never mid-print.

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use refab_bridge::channel::NotificationKind;
use refab_bridge::http::TrayClient;
use refab_bridge::supervisor::{BusyProbe, Change, ServerState, Supervisor};
use support::*;

#[tokio::test(flavor = "multi_thread")]
async fn server_supervised_and_restarted_after_crash() {
    let dir = tempfile::tempdir().unwrap();
    let sup = Supervisor::start(config(dir.path()), fast(), idle());

    // Started with `serve --supervised`; `ready` read; the credential works.
    let first = generation(&sup, 1).await;
    assert!(first.ready.loopback.ip().is_loopback());
    assert!(first.ready.tray_credential.expose().starts_with("rft."));
    TrayClient::new(&first.ready).health().await.unwrap();
    assert!(matches!(
        sup.status().borrow().state,
        ServerState::Running { .. }
    ));
    assert_eq!(starts(dir.path()).len(), 1);

    // It crashes: the status says it is restarting, then it runs again with
    // a new credential.
    let mut status = sup.status();
    poke(first.ready.loopback, "/fake/crash").await;
    tokio::time::timeout(
        WAIT,
        status.wait_for(|s| matches!(s.state, ServerState::Restarting { .. })),
    )
    .await
    .expect("the status says restarting")
    .unwrap();
    let second = generation(&sup, 2).await;
    assert_ne!(
        second.ready.tray_credential.expose(),
        first.ready.tray_credential.expose()
    );
    TrayClient::new(&second.ready).health().await.unwrap();
    assert_eq!(starts(dir.path()).len(), 2);

    // It stops answering its health check: killed and started again.
    poke(second.ready.loopback, "/fake/hang").await;
    let third = generation(&sup, 3).await;
    TrayClient::new(&third.ready).health().await.unwrap();
    assert_eq!(starts(dir.path()).len(), 3);
    assert_eq!(sup.status().borrow().starts, 3);

    // Quit: `shutdown` is sent and the server exits by itself.
    sup.shutdown().await;
    assert_eq!(sup.status().borrow().state, ServerState::Stopped);
    assert!(sup.session().is_none());
    assert_eq!(log(dir.path()).last().map(String::as_str), Some("shutdown"));
}

#[tokio::test(flavor = "multi_thread")]
async fn migrations_never_run_mid_print() {
    let dir = tempfile::tempdir().unwrap();
    let printing = Arc::new(AtomicBool::new(true));
    let probe = printing.clone();
    let busy: Arc<dyn BusyProbe> = Arc::new(move || probe.load(Ordering::SeqCst));
    let sup = Supervisor::start(config(dir.path()), fast(), busy);
    generation(&sup, 1).await;

    // An update brings a new server binary, which migrates the database when
    // it starts; and phone access is turned on. Both need a restart.
    let v2 = dir
        .path()
        .join(format!("refab-fake-api-v2{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(fake_server(), &v2).unwrap();
    sup.request(Change::ServerBinary(v2.clone())).await;
    let lan = "192.168.1.20:47101".parse().unwrap();
    sup.request(Change::PhoneAccess(Some(lan))).await;

    // A printer prints: nothing restarts, and the status says why it waits.
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(starts(dir.path()), ["start exe=refab-fake-api lan=-"]);
    assert_eq!(sup.session().unwrap().generation, 1);
    assert!(sup.status().borrow().waiting_for_prints.is_some());

    // The server crashes mid-print: it is started again at once, with the
    // binary and settings it had, so nothing migrates.
    poke(sup.session().unwrap().ready.loopback, "/fake/crash").await;
    let second = generation(&sup, 2).await;
    assert_eq!(second.ready.lan, None);
    assert_eq!(
        starts(dir.path()),
        [
            "start exe=refab-fake-api lan=-",
            "start exe=refab-fake-api lan=-"
        ]
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(sup.session().unwrap().generation, 2);
    assert!(sup.status().borrow().waiting_for_prints.is_some());

    // The print ends: one planned restart, with the new binary and the
    // phones' listener.
    printing.store(false, Ordering::SeqCst);
    let third = generation(&sup, 3).await;
    assert_eq!(third.ready.lan, Some(lan));
    assert_eq!(
        starts(dir.path()).last().unwrap(),
        "start exe=refab-fake-api-v2 lan=192.168.1.20:47101"
    );
    assert_eq!(sup.status().borrow().waiting_for_prints, None);
    // The old server was asked to stop, not killed.
    assert!(log(dir.path()).contains(&"shutdown".to_owned()));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(starts(dir.path()).len(), 3);
    sup.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_never_gets_ready_is_restarted() {
    let dir = tempfile::tempdir().unwrap();
    // A "server" that is not one: prints nothing and exits; restarted with
    // backoff, never reported running.
    let mut config = config(dir.path());
    config.args = vec!["wrong".into()];
    let sup = Supervisor::start(config, fast(), idle());
    let mut status = sup.status();
    tokio::time::timeout(
        WAIT,
        status.wait_for(|s| matches!(s.state, ServerState::Restarting { .. })),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(sup.session().is_none());
    sup.shutdown().await;
    assert_eq!(sup.status().borrow().state, ServerState::Stopped);
}

#[tokio::test(flavor = "multi_thread")]
async fn notifications_reach_the_tray_and_unknown_lines_are_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let sup = Supervisor::start(config(dir.path()), fast(), idle());
    let first = generation(&sup, 1).await;
    let mut events = sup.notifications();

    poke(first.ready.loopback, "/fake/notify").await;
    let n = tokio::time::timeout(WAIT, events.recv())
        .await
        .expect("a notification")
        .unwrap();
    assert_eq!(n.event_id, "evt_01JD7X8K3M5N6P7Q8R9S0T1V2W");
    assert_eq!(n.kind, NotificationKind::JobCompleted);
    assert_eq!(n.title, "Benchy finished");
    assert_eq!(n.detail.as_deref(), Some("Prusa MK4 is idle."));

    // The unknown type and the unreadable notification stopped nothing:
    // the same run of the server is up and healthy.
    tokio::time::sleep(Duration::from_millis(600)).await;
    let now = sup.session().expect("still running");
    assert_eq!(now.generation, 1);
    TrayClient::new(&now.ready).health().await.unwrap();
    assert_eq!(starts(dir.path()).len(), 1);
    sup.shutdown().await;
}
