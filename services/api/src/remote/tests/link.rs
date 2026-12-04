//! The whole server over real sockets: a phone reaches it through a
//! simulated NAT, and every way in or around is checked.

use std::net::SocketAddr;
use std::time::Duration;

use refab_remote_link::{Direction, LinkSecret, encode_knock, slot, verify_knock};
use serde_json::json;
use tokio::net::UdpSocket;

use super::harness::{Server, WAIT, next_note, now, random, wait_for};
use crate::listen::tests::http;
use crate::notifications::TrayKind;
use crate::remote::keys::{LinkKey, client_config};

/// Knock, hole punch through a NAT with address- and port-dependent
/// filtering, then HTTPS over a QUIC stream with the phone's credential.
/// The first connection tells the tray and the activity log; a second one
/// from the same network logs but does not notify.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_phone_reaches_the_pc_through_a_nat() {
    let mut s = Server::start().await;
    let p = s.ready_phone("Pixel 8").await;
    let c = s.connect(&p).await;
    assert!(
        c.nat.dropped() > 0,
        "the PC's knocks were dropped before the phone's"
    );

    let (status, res) = c.call(&p, Some(&p.cred), "GET", "/v1/printers", None).await;
    assert_eq!(status, 200, "{res}");
    let (status, me) = c.call(&p, Some(&p.cred), "GET", "/v1/me", None).await;
    assert_eq!((status, me["phone_id"].clone()), (200, json!(p.id)));
    // Several requests on one stream (kept alive).
    let mut stream = c.stream(&p.fingerprint).await.unwrap();
    for _ in 0..3 {
        let (status, _) = http(&mut stream, "GET", "/v1/printers", Some(&p.cred), None)
            .await
            .unwrap();
        assert_eq!(status, 200);
    }

    let note = next_note(&mut s.tray_notes, WAIT)
        .await
        .expect("the tray is told");
    assert_eq!(note.kind, TrayKind::RemoteConnected);
    assert_eq!(note.title, "Pixel 8 connected from outside your network");
    let msg = note.message();
    assert_eq!(msg["type"], "notification");
    assert_eq!(msg["kind"], "remote_connected");
    assert_eq!(
        msg["detail"],
        "Turn its Remote access off in Refab if this was not you."
    );

    let row = s.row(&p).await;
    assert_eq!(
        (
            row["link_key"].clone(),
            row["remote"].clone(),
            row["remote_lapsed"].clone(),
            row["connected_remotely"].clone()
        ),
        (json!(true), json!(true), json!(false), json!(true)),
        "{row}"
    );
    let (_, status) = s.tray_call("GET", "/v1/remote-link", None).await;
    assert_eq!(status["phones_connected"], 1, "{status}");
    assert_eq!(status["connected_phones"], json!([p.id]));
    assert_eq!(status["addresses"][0]["addr"], s.udp.to_string());

    let (_, log) = s.tray_call("GET", "/v1/activity?limit=50", None).await;
    let connected: Vec<_> = log["activity"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["action"] == "phone.remote_connected")
        .collect();
    assert_eq!(connected.len(), 1, "{log}");
    assert_eq!(connected[0]["detail"]["first"], true);
    assert_eq!(connected[0]["detail"]["path"], "punched");
    // The phone's address is in no log entry.
    assert!(!log.to_string().contains(&c.nat.outside.to_string()));

    // Again from the same network: logged, not notified.
    c.conn.close(0u32.into(), b"");
    let again = s.connect(&p).await;
    let (status, _) = again.call(&p, Some(&p.cred), "GET", "/v1/me", None).await;
    assert_eq!(status, 200);
    assert!(
        next_note(&mut s.tray_notes, Duration::from_millis(500))
            .await
            .is_none()
    );
}

/// QUIC with no knock first gets no answer at all: the handshake never
/// starts and nothing is kept for the sender.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quic_without_a_knock_gets_no_answer() {
    let s = Server::start().await;
    let p = s.ready_phone("Pixel 8").await;
    let mut endpoint = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
    endpoint.set_default_client_config(client_config(&p.key, p.pc_key).unwrap());
    let connecting = endpoint.connect(s.udp, "refab").unwrap();
    assert!(
        tokio::time::timeout(Duration::from_secs(3), connecting)
            .await
            .is_err(),
        "no handshake without a knock"
    );
    let sizes = s.link.gate().sizes();
    assert_eq!((sizes.allowed, sizes.failures), (0, 0));
    // A knock with a wrong secret opens nothing either.
    let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let t = now();
    let wrong = LinkSecret::new(random());
    sock.send_to(
        &encode_knock(&wrong.derive(), Direction::PhoneToPc, slot(t), t, random()),
        s.udp,
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(s.link.gate().sizes().allowed, 0);
}

/// A key that is not a paired phone's is refused in the handshake, even
/// after a valid knock (which needs the phone's link secret).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unpaired_key_is_refused() {
    let s = Server::start().await;
    let p = s.ready_phone("Pixel 8").await;
    let stranger = LinkKey::generate();
    let res = s.connect_as(&p, &stranger).await;
    let ok = match res {
        Err(_) => true,
        // The handshake may finish on the phone's side before the PC's
        // verdict arrives: then the connection is closed at once and no
        // stream is served.
        Ok(c) => c.closed().await,
    };
    assert!(ok, "a stranger's key gets no connection");
    assert!(!s.link.connected(&p.id));
}

/// Removing a phone in the Windows app cuts it off at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removing_a_phone_cuts_it_off_at_once() {
    let s = Server::start().await;
    let p = s.ready_phone("Pixel 8").await;
    let c = s.connect(&p).await;
    let (status, _) = s
        .tray_call("DELETE", &format!("/v1/phones/{}", p.id), None)
        .await;
    assert_eq!(status, 204);
    assert!(c.closed().await, "its connection is closed");
    assert!(!s.link.connected(&p.id));
    assert_eq!(s.link.gate().sizes().allowed, 0);
}

/// Turning a phone's remote access off closes its connections and ignores
/// its knocks; the tray's Disconnect closes them and leaves access on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_off_and_disconnect_close_the_phones_connections() {
    let s = Server::start().await;
    let p = s.ready_phone("Pixel 8").await;
    let c = s.connect(&p).await;
    // Disconnect is the tray's: the phone itself cannot call it.
    let path = format!("/v1/phones/{}/disconnect-remote", p.id);
    let (status, res) = c.call(&p, Some(&p.cred), "POST", &path, None).await;
    assert_eq!(
        (status, res["error"]["code"].clone()),
        (403, json!("tray_only")),
        "{res}"
    );
    let (status, res) = s.tray_call("POST", &path, None).await;
    assert_eq!((status, res["closed"].clone()), (200, json!(1)), "{res}");
    assert!(c.closed().await);
    assert_eq!(s.row(&p).await["remote"], true, "remote access stays on");
    let (status, _) = s
        .tray_call("POST", "/v1/phones/pho_nope/disconnect-remote", None)
        .await;
    assert_eq!(status, 404);

    let c = s.connect(&p).await;
    s.remote(&p, false).await;
    assert!(c.closed().await);
    assert!(!s.link.connected(&p.id));
    // Its knocks are ignored now.
    let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let t = now();
    sock.send_to(
        &encode_knock(
            &p.secret.derive(),
            Direction::PhoneToPc,
            slot(t),
            t,
            random(),
        ),
        s.udp,
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(s.link.gate().sizes().allowed, 0);
}

/// Over the link only the phone's own credential is accepted (another
/// phone's, the tray's: 401), pairing is not served, and neither are the
/// hub nor the MCP endpoint.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_link_serves_only_this_phone_and_the_phone_surface() {
    let s = Server::start_with(true).await;
    let a = s.ready_phone("Pixel 8").await;
    let b = s.pair("Galaxy", true).await;
    s.remote(&b, true).await;
    let c = s.connect(&a).await;
    for token in [b.cred.as_str(), &s.tray(), "rfp.nonsense"] {
        let (status, res) = c.call(&a, Some(token), "GET", "/v1/me", None).await;
        assert_eq!(status, 401, "{res}");
    }
    let (status, _) = c.call(&a, None, "GET", "/v1/me", None).await;
    assert_eq!(status, 401);
    for (method, path) in [
        ("POST", "/v1/pairing/claim"),
        ("POST", "/v1/pairing/qr"),
        ("GET", refab_protocol::pairing::HUB_PATH),
        ("POST", refab_protocol::pairing::PAIR_PATH),
        ("POST", refab_protocol::pairing::CHALLENGE_PATH),
        ("GET", "/mcp"),
        ("POST", "/v1/mcp"),
    ] {
        let (status, _) = c
            .call(&a, Some(&a.cred), method, path, Some(json!({})))
            .await;
        assert_eq!(status, 404, "{method} {path} over the link");
    }
    // The phone's own credential still works on the same connection.
    let (status, _) = c.call(&a, Some(&a.cred), "GET", "/v1/me", None).await;
    assert_eq!(status, 200);
}

/// The switch and the per-phone remote access are the tray's and a
/// person's: a phone gets `403 tray_only` (on the local network and over
/// the link), an agent `403 human_only`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_switches_are_tray_only_and_human_only() {
    let s = Server::start().await;
    let p = s.ready_phone("Pixel 8").await;
    let c = s.connect(&p).await;
    let (status, grant) = s
        .tray_call(
            "POST",
            "/v1/grants",
            Some(json!({"name": "Claude Desktop", "scopes": ["view", "control"]})),
        )
        .await;
    assert_eq!(status, 201, "{grant}");
    let agent = grant["token"].as_str().unwrap().to_owned();
    let phone_path = format!("/v1/phones/{}", p.id);
    let disconnect = format!("/v1/phones/{}/disconnect-remote", p.id);
    let calls = [
        ("GET", "/v1/remote-link", None),
        ("POST", "/v1/remote-link", Some(json!({"enabled": false}))),
        ("PATCH", phone_path.as_str(), Some(json!({"remote": false}))),
        ("POST", disconnect.as_str(), None),
    ];
    for (method, path, body) in calls.clone() {
        let (status, res) = s.lan(Some(&p.cred), method, path, body.clone()).await;
        assert_eq!(
            (status, res["error"]["code"].clone()),
            (403, json!("tray_only")),
            "{method} {path} {res}"
        );
        let (status, res) = c.call(&p, Some(&p.cred), method, path, body.clone()).await;
        assert_eq!(
            (status, res["error"]["code"].clone()),
            (403, json!("tray_only")),
            "{method} {path} over the link {res}"
        );
        let (status, res) = s.loopback_as(&agent, method, path, body).await;
        assert_eq!(
            (status, res["error"]["code"].clone()),
            (403, json!("human_only")),
            "{method} {path} as an agent {res}"
        );
    }
    // Nothing changed.
    assert!(s.link.connected(&p.id));
    let (status, res) = s.tray_call("GET", "/v1/remote-link", None).await;
    assert_eq!(
        (status, res["enabled"].clone()),
        (200, json!(true)),
        "{res}"
    );
    assert!(
        res.get("remote_link").is_none(),
        "the status object is bare"
    );
}

/// Turning the link off closes every connection and the port; Stop
/// everything turns it off too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn turning_off_and_the_kill_switch_close_the_link() {
    let s = Server::start().await;
    let p = s.ready_phone("Pixel 8").await;
    let c = s.connect(&p).await;
    let status = s.switch(false).await;
    assert_eq!(
        (status["enabled"].clone(), status["running"].clone()),
        (json!(false), json!(false))
    );
    assert!(c.closed().await);
    assert_eq!(s.link.port().await, None);
    // The port closes once QUIC's closing connections have drained (a
    // few round trips): then it can be bound again.
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        if let Ok(u) = UdpSocket::bind(s.udp).await {
            drop(u);
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the port stays open"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    s.switch(true).await;
    let c = s.connect(&p).await;
    let (status, res) = s.tray_call("POST", "/v1/kill-switch", None).await;
    assert_eq!(status, 200, "{res}");
    assert!(c.closed().await, "Stop everything closed the link");
    let (_, status) = s.tray_call("GET", "/v1/remote-link", None).await;
    assert_eq!(
        (status["enabled"].clone(), status["running"].clone()),
        (json!(false), json!(false))
    );
    let (_, log) = s.tray_call("GET", "/v1/activity?limit=50", None).await;
    assert!(
        log["activity"].as_array().unwrap().iter().any(|e| {
            e["action"] == "remote_link.disabled" && e["detail"]["reason"] == "kill_switch"
        }),
        "{log}"
    );
}

/// Off by default (the link and each phone's remote access); a phone
/// paired without a link key cannot get remote access.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn everything_starts_off() {
    let s = Server::start().await;
    let (status, res) = s.tray_call("GET", "/v1/remote-link", None).await;
    assert_eq!(status, 200, "{res}");
    assert_eq!(
        (res["enabled"].clone(), res["running"].clone()),
        (json!(false), json!(false))
    );
    assert_eq!(res["port"], 47102);
    assert_eq!(res["port_mapping"], true);
    assert_eq!(res["phones_connected"], 0);

    let old = s.pair("Old phone", false).await;
    let row = s.row(&old).await;
    assert_eq!(
        (
            row["link_key"].clone(),
            row["remote"].clone(),
            row["connected_remotely"].clone()
        ),
        (json!(false), json!(false), json!(false))
    );
    let (status, res) = s
        .tray_call(
            "PATCH",
            &format!("/v1/phones/{}", old.id),
            Some(json!({"remote": true})),
        )
        .await;
    assert_eq!(
        (status, res["error"]["code"].clone()),
        (409, json!("no_link_key")),
        "{res}"
    );
    assert_eq!(s.row(&old).await["remote"], false);

    let new = s.pair("New phone", true).await;
    let row = s.row(&new).await;
    assert_eq!(
        (
            row["link_key"].clone(),
            row["remote"].clone(),
            row["remote_lapsed"].clone()
        ),
        (json!(true), json!(false), json!(false))
    );
    // With the link on, a phone without remote access is not published
    // for and its knocks open nothing.
    s.switch(true).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(
        s.dht.is_empty(),
        "nothing published for a phone without remote access"
    );
    let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let t = now();
    sock.send_to(
        &encode_knock(
            &new.secret.derive(),
            Direction::PhoneToPc,
            slot(t),
            t,
            random(),
        ),
        s.udp,
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(s.link.gate().sizes().allowed, 0);
}

/// The PC knocks back only to the knock record's addresses, at most 8, 4
/// a second each, and one burst per phone at a time: a newer knock ends
/// the one before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_pc_knocks_back_within_its_limits() {
    let s = Server::start().await;
    let p = s.ready_phone("Pixel 8").await;
    s.pc_addr(&p).await;
    let mut sinks = Vec::new();
    for _ in 0..8 {
        sinks.push(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    }
    let addrs: Vec<SocketAddr> = sinks.iter().map(|u| u.local_addr().unwrap()).collect();
    let count = |sinks: &[UdpSocket]| {
        let d = p.secret.derive();
        sinks
            .iter()
            .map(|u| {
                let mut n = 0;
                let mut buf = [0u8; 64];
                while let Ok((len, from)) = u.try_recv_from(&mut buf) {
                    assert_eq!(from, s.udp);
                    verify_knock(&d, Direction::PcToPhone, &buf[..len], now()).expect("RFP1");
                    n += 1;
                }
                n
            })
            .collect::<Vec<usize>>()
    };
    s.knock_record(&p, addrs.clone()).await;
    wait_for(|| {
        count(&sinks[..1])
            .first()
            .is_some_and(|&n| n > 0)
            .then_some(())
    })
    .await;
    count(&sinks);
    tokio::time::sleep(Duration::from_secs(2)).await;
    for n in count(&sinks) {
        // 4 a second: 8 in 2 s, give or take scheduling.
        assert!((4..=11).contains(&n), "{n} knocks in 2 s");
    }
    // A newer knock with half the addresses: those keep their rate (not
    // doubled), the others stop.
    s.knock_record(&p, addrs[..4].to_vec()).await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    count(&sinks);
    tokio::time::sleep(Duration::from_secs(2)).await;
    let counts = count(&sinks);
    for n in &counts[..4] {
        assert!((4..=11).contains(n), "{counts:?}");
    }
    assert_eq!(&counts[4..], &[0, 0, 0, 0], "{counts:?}");
}

/// When the phone changes networks it knocks from its new address before
/// QUIC moves there: the knock opens the new address and the open
/// connection carries on (QUIC path validation). Without the knock,
/// nothing from the new address reaches QUIC.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_connection_moves_to_a_new_address_after_a_knock() {
    let s = Server::start().await;
    let p = s.ready_phone("Pixel 8").await;
    let mut c = s.connect(&p).await;
    let (status, _) = c.call(&p, Some(&p.cred), "GET", "/v1/me", None).await;
    assert_eq!(status, 200);
    let old = c.nat.outside;

    // A new network, no knock: the PC hears nothing from it.
    c.nat.rebind().await;
    let stuck = tokio::time::timeout(
        Duration::from_secs(2),
        c.call(&p, Some(&p.cred), "GET", "/v1/me", None),
    )
    .await;
    assert!(
        stuck.is_err(),
        "no traffic from an address that did not knock"
    );
    assert!(s.link.gate().phone_at(c.nat.outside).is_none());

    // The knock from the new address, then QUIC moves there.
    let t = now();
    let k = encode_knock(
        &p.secret.derive(),
        Direction::PhoneToPc,
        slot(t),
        t,
        random(),
    );
    c.nat.send_out(&k).await;
    wait_for(|| s.link.gate().phone_at(c.nat.outside)).await;
    let (status, me) = tokio::time::timeout(WAIT, c.call(&p, Some(&p.cred), "GET", "/v1/me", None))
        .await
        .expect("the connection carries on from the new address");
    assert_eq!((status, me["phone_id"].clone()), (200, json!(p.id)));
    assert_ne!(old, c.nat.outside);
    assert!(s.link.connected(&p.id));
}

/// R-04: over the link every request carries this phone's valid device
/// credential (spec, "What it is and is not"), checked before the router:
/// a route that asks for no credential (`/healthz`, or one added later by
/// mistake) is not reachable with none, or with a forged one that only
/// names this phone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_request_over_the_link_needs_this_phones_credential() {
    let s = Server::start().await;
    let a = s.ready_phone("Pixel 8").await;
    let c = s.connect(&a).await;
    let forged = format!("rfp.{}.{}", a.id, "0".repeat(64));
    for token in [None, Some(forged.as_str())] {
        let (status, res) = c.call(&a, token, "GET", "/healthz", None).await;
        assert_eq!(status, 401, "{token:?}: {res}");
    }
    let (status, _) = c.call(&a, Some(&a.cred), "GET", "/healthz", None).await;
    assert_eq!(status, 200);
}

/// R-04: a phone's remote access ending while the link reads which phones
/// have it must not bring it back. Without the guard, a refresh that read
/// the phones just before the change put the phone's key back into the
/// gate and the QUIC verifier until the next poll.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cut_during_a_refresh_stays_cut() {
    let s = Server::start().await;
    let p = s.ready_phone("Pixel 8").await;
    // A refresh reads the phones: p still has remote access.
    let stale = s.link.snapshot().await.unwrap();
    // The person turns its remote access off now.
    s.remote(&p, false).await;
    // The refresh goes on with what it read: it must not be applied.
    assert!(!s.link.apply(&stale), "a stale read is not applied");
    assert_eq!(s.link.keys.phone(&p.key.public()), None);
    let t = now();
    let k = encode_knock(
        &p.secret.derive(),
        Direction::PhoneToPc,
        slot(t),
        t,
        random(),
    );
    let from: SocketAddr = "198.51.100.7:4000".parse().unwrap();
    assert_eq!(s.link.gate().on_knock(from, &k), None);
    // A fresh read applies, and p stays out.
    let fresh = s.link.snapshot().await.unwrap();
    assert!(s.link.apply(&fresh));
    assert_eq!(s.link.keys.phone(&p.key.public()), None);
}

/// R-04: Stop everything from a phone over the link stops the printers
/// and turns the link off, and the phone still gets the answer: the link
/// closes once the kill switch's answer has gone out, so a Stop that
/// worked is not shown on the phone as failed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_everything_over_the_link_answers_then_closes_it() {
    let s = Server::start().await;
    let p = s.ready_phone("Pixel 8").await;
    let c = s.connect(&p).await;
    let (status, res) = tokio::time::timeout(
        WAIT,
        c.call(&p, Some(&p.cred), "POST", "/v1/kill-switch", None),
    )
    .await
    .expect("the phone gets an answer");
    assert_eq!(status, 200, "{res}");
    assert!(c.closed().await, "then the link closes");
    let (_, status) = s.tray_call("GET", "/v1/remote-link", None).await;
    assert_eq!(
        (status["enabled"].clone(), status["running"].clone()),
        (json!(false), json!(false))
    );
}
