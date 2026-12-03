//! The connection loop against an in-process fake hub (plain HTTP and ws on
//! 127.0.0.1). Spec: `docs/specs/bridge-hub-protocol.md`, "Connection
//! lifecycle", "Delivery rules".

mod support;

use std::sync::Arc;
use std::time::Duration;

use refab_link::backoff::Backoff;
use refab_link::{
    ClockStatus, Cloud, DeviceIdentity, DeviceKey, Link, LinkConfig, LinkExit, LinkHandle,
    LinkStatus, MAX_CLOCK_SKEW, MemoryKeyStore,
};
use refab_protocol::events::{
    Hello, JobFinished, LocalSettings, PrinterSnapshot, PrinterState, StateSnapshot,
};
use refab_protocol::{AckStatus, BridgeBody, JobId, PrinterId, RejectReason};
use serde_json::{Value, json};
use support::*;

fn hello() -> Hello {
    Hello {
        bridge_version: "0.1.0-test".into(),
        os: "Windows 11 (test)".into(),
        capabilities: vec!["usb".into()],
    }
}

fn snapshot() -> StateSnapshot {
    StateSnapshot {
        printers: vec![PrinterSnapshot {
            printer_id: PrinterId::parse(PRINTER).unwrap(),
            state: PrinterState::Idle,
            local_settings: LocalSettings {
                allow_auto_approve: false,
                interrupted_at: None,
            },
            job_id: None,
            telemetry: None,
        }],
    }
}

/// Fast settings for tests: short backoff, no pings unless asked.
fn config() -> LinkConfig {
    let mut config = LinkConfig::new(hello());
    config.backoff_min = Duration::from_millis(10);
    config.backoff_max = Duration::from_millis(50);
    config.ping_interval = Duration::from_secs(3600);
    config.silence_timeout = Duration::from_secs(3600);
    config
}

fn start_link(
    cloud: Cloud,
    store: Arc<MemoryKeyStore>,
    handler: Arc<TestHandler>,
    config: LinkConfig,
) -> (LinkHandle, tokio::task::JoinHandle<LinkExit>) {
    let (link, handle) = Link::new(
        cloud,
        store,
        handler,
        Arc::new(FixedSnapshot(snapshot())),
        config,
    );
    let link = link.with_backoff(Backoff::with_jitter(
        Duration::from_millis(10),
        Duration::from_millis(50),
        Box::new(|| 0.5),
    ));
    (handle, tokio::spawn(link.run()))
}

async fn stop(handle: LinkHandle, task: tokio::task::JoinHandle<LinkExit>) {
    handle.stop();
    let exit = tokio::time::timeout(WAIT, task).await.unwrap().unwrap();
    assert_eq!(exit, LinkExit::Stopped);
    assert_eq!(*handle.status().borrow(), LinkStatus::Stopped);
}

/// Read hello and the snapshot (and check they come first).
async fn expect_hello_and_snapshot(conn: &mut HubConn) {
    let first = conn.recv().await;
    assert_eq!(first["type"], "hello", "{first}");
    assert_eq!(first["payload"], serde_json::to_value(hello()).unwrap());
    let second = conn.recv().await;
    assert_eq!(second["type"], "state.snapshot", "{second}");
    assert_eq!(second["payload"], serde_json::to_value(snapshot()).unwrap());
}

#[tokio::test]
async fn hello_then_snapshot_first() {
    let mut hub = FakeHub::start().await;
    let (cloud, store, _) = paired(&hub).await;
    let handler = Arc::new(TestHandler::accepting());
    let (link, handle) = Link::new(
        cloud,
        store,
        handler,
        Arc::new(FixedSnapshot(snapshot())),
        config(),
    );
    // An event reported before the link connects waits in the outbox.
    let job = JobId::parse(JOB).unwrap();
    let event = handle
        .send(
            Some(PrinterId::parse(PRINTER).unwrap()),
            BridgeBody::JobFinished(JobFinished { job_id: job }),
        )
        .unwrap();
    assert_eq!(handle.outbox().with(|b| b.len()), 1);
    let task = tokio::spawn(link.run());

    // First connection: hello, snapshot, then the buffered event.
    let mut conn = hub.next_conn().await;
    expect_hello_and_snapshot(&mut conn).await;
    let flushed = conn.recv_no_ping().await;
    assert_eq!(flushed["type"], "job.finished");
    assert_eq!(flushed["id"], event.as_str());
    assert_eq!(flushed["printer_id"], PRINTER);
    assert!(handle.outbox().with(|b| b.is_empty()));

    // While connected, an event goes straight out.
    handle
        .send(None, BridgeBody::Ping(Default::default()))
        .unwrap();
    assert_eq!(conn.recv().await["type"], "ping");

    // The hub drops the socket: the next connection starts with hello and
    // the snapshot again, and the event is not sent twice.
    conn.drop_tcp();
    let mut conn = hub.next_conn().await;
    expect_hello_and_snapshot(&mut conn).await;
    assert!(conn.drain(Duration::from_millis(200)).await.is_empty());

    // A clean close by the hub: the same again.
    conn.close();
    let mut conn = hub.next_conn().await;
    expect_hello_and_snapshot(&mut conn).await;
    assert_eq!(*handle.status().borrow(), LinkStatus::Connected);

    stop(handle, task).await;
}

#[tokio::test]
async fn commands_go_to_handler_only() {
    let mut hub = FakeHub::start().await;
    let (cloud, store, _) = paired(&hub).await;
    // The handler (the gate) decides everything, expiry included.
    let handler = Arc::new(TestHandler::new(Box::new(|command| {
        match command.body().type_name() {
            "job.pause" => AckStatus::Accepted,
            "printer.home" => AckStatus::Rejected {
                reason: RejectReason::NotAllowed,
            },
            _ => AckStatus::Expired,
        }
    })));
    let (handle, task) = start_link(cloud, store, handler.clone(), config());
    let mut conn = hub.next_conn().await;
    expect_hello_and_snapshot(&mut conn).await;

    let now = now_secs();
    let home = json!({
        "v": 0, "type": "printer.home", "id": cmd_id(2), "ts": ts(now),
        "expires_at": ts(now + 60), "printer_id": PRINTER, "payload": {"axes": ["x"]},
    });
    // Expired long ago: the link still does not judge it; the gate does.
    let stale_cancel = json!({
        "v": 0, "type": "job.cancel", "id": cmd_id(3), "ts": ts(now - 3600),
        "expires_at": ts(now - 3540), "printer_id": PRINTER, "payload": {"job_id": JOB},
    });
    // Does not parse (empty axes), but its id can be read.
    let malformed = json!({
        "v": 0, "type": "printer.home", "id": cmd_id(4), "ts": ts(now),
        "expires_at": ts(now + 60), "printer_id": PRINTER, "payload": {"axes": []},
    });
    // No readable id: nothing to ack.
    let anonymous = json!({"v": 0, "type": "job.pause", "payload": {}});
    conn.send(pause_command(1));
    conn.send(home);
    conn.send(stale_cancel);
    conn.send(malformed);
    conn.send_text("this is not json");
    conn.send(anonymous);
    conn.send(pause_command(5));

    let mut acks = Vec::new();
    for _ in 0..5 {
        let ack = conn.recv_no_ping().await;
        assert_eq!(ack["type"], "ack", "{ack}");
        acks.push(ack);
    }
    // Acks go out as each check finishes (G-07): compared by ID.
    let mut summary: Vec<(String, Value)> = acks
        .iter()
        .map(|a| {
            let p = &a["payload"];
            (
                p["command_id"].as_str().unwrap().to_owned(),
                json!([p["status"], p["reason"]]),
            )
        })
        .collect();
    summary.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        summary,
        [
            (cmd_id(1), json!(["accepted", null])),
            (cmd_id(2), json!(["rejected", "not_allowed"])),
            (cmd_id(3), json!(["expired", null])),
            (cmd_id(4), json!(["rejected", "malformed"])),
            (cmd_id(5), json!(["accepted", null])),
        ]
    );
    // Acks name the command's printer.
    assert!(acks.iter().all(|a| a["printer_id"] == PRINTER));
    // Every parsed command reached the handler once, in order; the malformed
    // one did not. The link sent nothing but the acks: it ran nothing.
    assert_eq!(handler.seen(), [cmd_id(1), cmd_id(2), cmd_id(3), cmd_id(5)]);
    assert!(conn.drain(Duration::from_millis(200)).await.is_empty());

    stop(handle, task).await;
}

/// The next ack from the hub's side, its command ID.
async fn next_ack(conn: &mut HubConn) -> String {
    let ack = conn.recv_no_ping().await;
    assert_eq!(ack["type"], "ack", "{ack}");
    ack["payload"]["command_id"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn link_handles_a_stop_while_a_start_is_being_checked() {
    let mut hub = FakeHub::start().await;
    let (cloud, store, _) = paired(&hub).await;
    let handler = Arc::new(TestHandler::accepting().holding("job.start"));
    let (handle, task) = start_link(cloud, store, handler.clone(), config());
    let mut conn = hub.next_conn().await;
    expect_hello_and_snapshot(&mut conn).await;

    // A start whose check (the G-code scan) takes long.
    conn.send(start_command(10, PRINTER));
    tokio::time::timeout(WAIT, handler.entered.notified())
        .await
        .unwrap();
    // A pause for the same printer, read after it: checked and acked now.
    conn.send(pause_command(11));
    assert_eq!(next_ack(&mut conn).await, cmd_id(11));
    // A home for the same printer keeps its place behind the start ...
    conn.send(home_command(12, PRINTER));
    // ... while one for another printer does not wait.
    conn.send(home_command(13, PRINTER_B));
    assert_eq!(next_ack(&mut conn).await, cmd_id(13));
    assert!(conn.drain(Duration::from_millis(200)).await.is_empty());
    // Each was handed over the moment it was read, in order.
    assert_eq!(
        handler.seen(),
        [cmd_id(10), cmd_id(11), cmd_id(12), cmd_id(13)]
    );

    handler.release.notify_one();
    assert_eq!(next_ack(&mut conn).await, cmd_id(10));
    assert_eq!(next_ack(&mut conn).await, cmd_id(12));
    assert_eq!(
        handler.decided(),
        [cmd_id(11), cmd_id(13), cmd_id(10), cmd_id(12)]
    );
    // Each command was handled once.
    assert!(conn.drain(Duration::from_millis(200)).await.is_empty());
    stop(handle, task).await;
}

#[tokio::test]
async fn a_device_scoped_command_follows_earlier_ones_and_leads_later_ones() {
    let mut hub = FakeHub::start().await;
    let (cloud, store, _) = paired(&hub).await;
    let handler = Arc::new(TestHandler::accepting().holding("job.start"));
    let (handle, task) = start_link(cloud, store, handler.clone(), config());
    let mut conn = hub.next_conn().await;
    expect_hello_and_snapshot(&mut conn).await;

    conn.send(start_command(20, PRINTER));
    tokio::time::timeout(WAIT, handler.entered.notified())
        .await
        .unwrap();
    // Device-scoped: after the start. Then a home for another printer:
    // after the device-scoped one. A stop still goes at once.
    conn.send(scan_command(21));
    conn.send(home_command(22, PRINTER_B));
    conn.send(pause_command(23));
    assert_eq!(next_ack(&mut conn).await, cmd_id(23));
    assert!(conn.drain(Duration::from_millis(200)).await.is_empty());

    handler.release.notify_one();
    assert_eq!(next_ack(&mut conn).await, cmd_id(20));
    assert_eq!(next_ack(&mut conn).await, cmd_id(21));
    assert_eq!(next_ack(&mut conn).await, cmd_id(22));
    assert_eq!(
        handler.decided(),
        [cmd_id(23), cmd_id(20), cmd_id(21), cmd_id(22)]
    );
    stop(handle, task).await;
}

#[test]
fn stop_direction_is_pause_cancel_emergency_stop_and_heater_off() {
    use refab_link::is_stop_direction;
    use refab_protocol::CommandBody;
    use refab_protocol::commands::{Empty, JobRef, SetTemperature};
    use refab_protocol::events::Heater;
    let job = JobRef {
        job_id: JobId::parse(JOB).unwrap(),
    };
    let heat = |target_c| {
        CommandBody::PrinterSetTemperature(SetTemperature {
            heater: Heater::Nozzle,
            index: 0,
            target_c,
        })
    };
    assert!(is_stop_direction(&CommandBody::JobPause(job.clone())));
    assert!(is_stop_direction(&CommandBody::JobCancel(job)));
    assert!(is_stop_direction(&CommandBody::PrinterEmergencyStop(
        Empty {}
    )));
    assert!(is_stop_direction(&heat(0.0)));
    assert!(!is_stop_direction(&heat(200.0)));
    assert!(!is_stop_direction(&CommandBody::DiscoveryScan(Empty {})));
}

#[tokio::test]
async fn no_outbound_command_queue_survives_reconnect() {
    let mut hub = FakeHub::start().await;
    let (cloud, store, _) = paired(&hub).await;
    let handler = Arc::new(TestHandler::accepting().holding("job.cancel"));
    let (handle, task) = start_link(cloud, store, handler.clone(), config());

    let mut conn = hub.next_conn().await;
    expect_hello_and_snapshot(&mut conn).await;
    conn.send(pause_command(1));
    assert_eq!(
        conn.recv_no_ping().await["payload"]["command_id"],
        cmd_id(1)
    );

    // A command is with the gate when the hub drops the socket.
    let now = now_secs();
    conn.send(json!({
        "v": 0, "type": "job.cancel", "id": cmd_id(2), "ts": ts(now),
        "expires_at": ts(now + 60), "printer_id": PRINTER, "payload": {"job_id": JOB},
    }));
    tokio::time::timeout(WAIT, handler.entered.notified())
        .await
        .unwrap();
    conn.drop_tcp();
    drop(conn);
    handler.release.notify_one();

    // The next connection starts clean: hello and snapshot first, and no
    // command is handed to the gate again.
    let mut conn = hub.next_conn().await;
    expect_hello_and_snapshot(&mut conn).await;
    let rest = conn.drain(Duration::from_millis(300)).await;
    // At most the late ack of the held command, sent as an event.
    assert!(
        rest.iter()
            .all(|m| m["type"] == "ack" && m["payload"]["command_id"] == cmd_id(2)),
        "{rest:?}"
    );
    assert_eq!(handler.seen(), [cmd_id(1), cmd_id(2)]);

    // New commands on the new connection are handled; old ones never come back.
    conn.send(pause_command(3));
    let ack = conn.recv_no_ping().await;
    assert_eq!(ack["payload"]["command_id"], cmd_id(3));
    assert_eq!(handler.seen(), [cmd_id(1), cmd_id(2), cmd_id(3)]);

    stop(handle, task).await;
}

#[tokio::test]
async fn pong_server_time_sets_the_clock_offset() {
    let mut hub = FakeHub::start().await;
    let (cloud, store, _) = paired(&hub).await;
    hub.state().pong_offset_secs = Some(120);
    let mut config = config();
    config.ping_interval = Duration::from_millis(50);
    let (handle, task) = start_link(cloud, store, Arc::new(TestHandler::accepting()), config);
    assert_eq!(handle.clock().status(), ClockStatus::Unknown);

    let mut conn = hub.next_conn().await;
    expect_hello_and_snapshot(&mut conn).await;
    assert_eq!(conn.recv().await["type"], "ping");
    let deadline = tokio::time::Instant::now() + WAIT;
    while handle.clock().status() == ClockStatus::Unknown {
        assert!(tokio::time::Instant::now() < deadline, "no offset measured");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let ClockStatus::Known { offset_secs } = handle.clock().status() else {
        unreachable!()
    };
    assert!((119..=121).contains(&offset_secs), "{offset_secs}");
    assert!(!handle.clock().status().is_within(MAX_CLOCK_SKEW));

    // The hub's clock agrees again: the offset follows.
    hub.state().pong_offset_secs = Some(0);
    let deadline = tokio::time::Instant::now() + WAIT;
    while !handle.clock().status().is_within(MAX_CLOCK_SKEW) {
        assert!(tokio::time::Instant::now() < deadline, "offset not updated");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    stop(handle, task).await;
}

/// The first ping goes right after the snapshot, not one interval later:
/// until a pong measures the hub's clock the gate refuses starts
/// (`clock_skew`), so a start approved just after connecting must not wait.
#[tokio::test]
async fn first_ping_is_sent_on_connect() {
    let mut hub = FakeHub::start().await;
    let (cloud, store, _) = paired(&hub).await;
    hub.state().pong_offset_secs = Some(0);
    // An hour between pings: only the first one can arrive in this test.
    let (handle, task) = start_link(cloud, store, Arc::new(TestHandler::accepting()), config());
    let mut conn = hub.next_conn().await;
    expect_hello_and_snapshot(&mut conn).await;
    assert_eq!(conn.recv().await["type"], "ping");
    let deadline = tokio::time::Instant::now() + WAIT;
    while !handle.clock().status().is_within(MAX_CLOCK_SKEW) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "no offset right after connecting"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    stop(handle, task).await;
}

#[tokio::test]
async fn silent_hub_is_dropped_and_reconnected() {
    let mut hub = FakeHub::start().await;
    let (cloud, store, _) = paired(&hub).await;
    hub.state().pong_offset_secs = None;
    let mut config = config();
    config.silence_timeout = Duration::from_millis(300);
    let (handle, task) = start_link(cloud, store, Arc::new(TestHandler::accepting()), config);
    let mut first = hub.next_conn().await;
    expect_hello_and_snapshot(&mut first).await;
    // Nothing from the hub: the bridge reconnects on its own.
    let mut second = hub.next_conn().await;
    expect_hello_and_snapshot(&mut second).await;
    stop(handle, task).await;
}

#[tokio::test]
async fn revoked_or_unpaired_link_stops() {
    let hub = FakeHub::start().await;
    let (cloud, store, _) = paired(&hub).await;
    hub.state().revoked = true;
    let (handle, task) = start_link(
        cloud.clone(),
        store,
        Arc::new(TestHandler::accepting()),
        config(),
    );
    let exit = tokio::time::timeout(WAIT, task).await.unwrap().unwrap();
    assert_eq!(exit, LinkExit::Revoked);
    assert_eq!(*handle.status().borrow(), LinkStatus::Revoked);

    let (handle, task) = start_link(
        cloud,
        Arc::new(MemoryKeyStore::new()),
        Arc::new(TestHandler::accepting()),
        config(),
    );
    let exit = tokio::time::timeout(WAIT, task).await.unwrap().unwrap();
    assert_eq!(exit, LinkExit::NotPaired);
    assert_eq!(*handle.status().borrow(), LinkStatus::NotPaired);
}

#[tokio::test]
async fn unreachable_hub_backs_off_and_buffers() {
    // Nothing listens on this port: every attempt fails and is retried.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let cloud = Cloud::new(refab_link::ApiBase::parse(&format!("http://{addr}")).unwrap()).unwrap();
    let identity = DeviceIdentity {
        device_id: device_id(),
        key: DeviceKey::generate().unwrap(),
        token_keys: test_key_set(),
    };
    let store = Arc::new(MemoryKeyStore::with_identity(identity));
    let mut config = config();
    config.buffer_capacity = 3;
    let (handle, task) = start_link(cloud, store, Arc::new(TestHandler::accepting()), config);
    let mut status = handle.status();
    tokio::time::timeout(
        WAIT,
        status.wait_for(|s| matches!(s, LinkStatus::Waiting { .. })),
    )
    .await
    .unwrap()
    .unwrap();
    // Events while offline stay bounded.
    for _ in 0..10 {
        handle
            .send(None, BridgeBody::Ping(Default::default()))
            .unwrap();
    }
    assert_eq!(handle.outbox().with(|b| b.len()), 3);
    stop(handle, task).await;
}
