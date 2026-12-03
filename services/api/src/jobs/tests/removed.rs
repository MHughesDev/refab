//! Removed printers are forgotten (printers-api spec, "Removing a
//! printer"): every `config.sync` lists the bridge's complete set of
//! printers that are not removed, so a printer removed while its bridge was
//! offline is absent from the sync it gets on reconnect. `printer.remove`
//! is sent once and never again. The bridge's half (forgetting an absent
//! printer) is G-07's; these tests show the server's half, the syncs sent.

use std::collections::BTreeSet;

use refab_protocol::commands::ConfigSync;

use super::*;
use crate::fleet::{self, Rename};

fn tray(t: &T) -> Person {
    Person::new(PersonVia::Tray, t.app.install.person_id.clone())
}

/// The next `config.sync` (acked), and every other command read before it.
async fn next_sync(client: &mut Client) -> (ConfigSync, Vec<Command>) {
    let mut others = Vec::new();
    loop {
        let frame = tokio::time::timeout(Duration::from_secs(5), client.ws.next())
            .await
            .expect("a config.sync within 5 s")
            .expect("the session is open")
            .unwrap();
        let Message::Text(text) = frame else {
            continue;
        };
        if let HubMessage::Command(c) = serde_json::from_str::<HubMessage>(text.as_str()).unwrap() {
            if let CommandBody::ConfigSync(sync) = c.body() {
                let sync = sync.clone();
                client.ack(&c, AckStatus::Accepted).await;
                return (sync, others);
            }
            others.push(*c);
        }
    }
}

fn listed(sync: &ConfigSync) -> BTreeSet<PrinterId> {
    let ids: Vec<PrinterId> = sync.printers.iter().map(|p| p.printer_id.clone()).collect();
    let set: BTreeSet<PrinterId> = ids.iter().cloned().collect();
    assert_eq!(set.len(), ids.len(), "each printer once");
    set
}

fn set(printers: &[&PrinterId]) -> BTreeSet<PrinterId> {
    printers.iter().map(|p| (*p).clone()).collect()
}

#[tokio::test]
async fn config_sync_lists_every_printer_and_omits_removed_ones() {
    let t = T::new().await;
    let bridge = t.pair().await;
    let a = t.add_printer(&bridge.device_id, ender3()).await;
    let b = t.add_printer(&bridge.device_id, ender3()).await;
    let c = t.add_printer(&bridge.device_id, ender3()).await;
    // A printer of another bridge is never in this bridge's sync.
    let other = t.pair().await;
    let d = t.add_printer(&other.device_id, ender3()).await;

    let mut client = t.online(&bridge, &[a.clone(), b.clone(), c.clone()]).await;
    let (sync, _) = next_sync(&mut client).await;
    assert_eq!(listed(&sync), set(&[&a, &b, &c]), "on connect");
    assert!(!listed(&sync).contains(&d));

    // Removing B: `printer.remove` once, then a sync of the rest.
    assert!(fleet::remove_printer(&t.app, &tray(&t), &b).await.unwrap());
    let (sync, before) = next_sync(&mut client).await;
    assert_eq!(listed(&sync), set(&[&a, &c]), "after removing B");
    let removes: Vec<_> = before
        .iter()
        .filter(|c| c.body().type_name() == "printer.remove")
        .collect();
    assert_eq!(removes.len(), 1);
    assert_eq!(removes[0].printer_id(), Some(&b));

    // A change to one printer: the sync still carries the complete set.
    fleet::rename_printer(
        &t.app,
        &tray(&t),
        &a,
        Rename {
            name: "Ender 3 left".into(),
        },
    )
    .await
    .unwrap();
    let (sync, _) = next_sync(&mut client).await;
    assert_eq!(listed(&sync), set(&[&a, &c]), "after a change to A");

    // Every printer removed: an empty list, which forgets them all.
    fleet::remove_printer(&t.app, &tray(&t), &a).await.unwrap();
    let (sync, _) = next_sync(&mut client).await;
    assert_eq!(listed(&sync), set(&[&c]));
    fleet::remove_printer(&t.app, &tray(&t), &c).await.unwrap();
    let (sync, _) = next_sync(&mut client).await;
    assert!(sync.printers.is_empty(), "{:?}", listed(&sync));
    // Each sync is a new version.
    assert!(sync.config_version > 0);

    // Removed twice: not found, nothing sent.
    let e = fleet::remove_printer(&t.app, &tray(&t), &b)
        .await
        .unwrap_err();
    assert_eq!(code(&e), "not_found");
    assert!(client.quiet(200).await);
}

#[tokio::test]
async fn printer_removed_while_offline_is_forgotten_on_reconnect() {
    let t = T::new().await;
    let bridge = t.pair().await;
    let a = t.add_printer(&bridge.device_id, ender3()).await;
    let b = t.add_printer(&bridge.device_id, ender3()).await;
    let mut client = t.online(&bridge, &[a.clone(), b.clone()]).await;
    let (sync, _) = next_sync(&mut client).await;
    assert_eq!(listed(&sync), set(&[&a, &b]));

    // The bridge goes offline; B is removed meanwhile. `printer.remove`
    // cannot be sent, and is never sent later.
    drop(client);
    until(async || !t.hub.is_online(&bridge.device_id)).await;
    let relayed = fleet::remove_printer(&t.app, &tray(&t), &b).await.unwrap();
    assert!(!relayed);
    let log = t.activity("printer.removed").await;
    assert_eq!(log.len(), 1);
    assert!(log[0].3.contains("\"relayed\":false"), "{}", log[0].3);

    // It reconnects, still reporting B: the sync on connect omits B, so the
    // bridge forgets it. Nothing is replayed.
    let mut client = t.online(&bridge, std::slice::from_ref(&a)).await;
    client
        .send(
            None,
            BridgeBody::StateSnapshot(snapshot(&[a.clone(), b.clone()], PrinterState::Idle)),
        )
        .await;
    let (sync, before) = next_sync(&mut client).await;
    assert_eq!(listed(&sync), set(&[&a]), "on reconnect");
    assert!(before.is_empty(), "nothing replayed before the sync");
    assert!(client.quiet(300).await, "no printer.remove re-sent");

    // B's later reports are ignored: it is not this install's printer now.
    assert!(
        crate::jobs::ctx_of(&t.app, &b).await.unwrap().is_none(),
        "B stays removed"
    );
}
