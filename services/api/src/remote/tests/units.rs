//! The pieces: network IDs, the PC's link key, TLS 1.3 only, and each
//! phone's remote access (off by default, lapsing after 30 days).

use std::net::SocketAddr;
use std::sync::Arc;

use refab_protocol::{Secret, Timestamp};
use refab_remote_link::LinkSecret;
use rustls::pki_types::ServerName;
use tokio_rustls::{TlsAcceptor, TlsConnector};

use crate::clock::FixedClock;
use crate::listen::conns::Connections;
use crate::listen::tests::Pinned;
use crate::pairing::Phones;
use crate::pairing::phones::REMOTE_LAPSE_S;
use crate::remote::keys::{LinkKey, PhoneKeys, SECRET, server_tls};
use crate::remote::network_id;
use crate::secrets::{MemorySecretStore, SecretName, SecretStore};

fn addr(s: &str) -> SocketAddr {
    s.parse().unwrap()
}

/// A network ID is a keyed hash of the address's /24 (IPv4) or /48
/// (IPv6): the same network gives the same ID, another network or another
/// phone's secret a different one, and the address cannot be read back.
#[test]
fn network_ids_hash_the_prefix_per_phone() {
    let s = LinkSecret::new([7; 32]);
    let id = network_id(&s, addr("203.0.113.9:4000"));
    assert_eq!(id.len(), 16);
    assert!(id.chars().all(|c| c.is_ascii_hexdigit()));
    assert_eq!(id, network_id(&s, addr("203.0.113.200:5000")), "same /24");
    assert_eq!(
        id,
        network_id(&s, addr("[::ffff:203.0.113.1]:1")),
        "IPv4-mapped"
    );
    assert_ne!(id, network_id(&s, addr("203.0.114.9:4000")), "another /24");
    assert_ne!(
        id,
        network_id(&LinkSecret::new([8; 32]), addr("203.0.113.9:4000"))
    );
    let v6 = network_id(&s, addr("[2001:db8:1:2::5]:1"));
    assert_eq!(
        v6,
        network_id(&s, addr("[2001:db8:1:ffff::9]:1")),
        "same /48"
    );
    assert_ne!(v6, network_id(&s, addr("[2001:db8:2::5]:1")), "another /48");
    assert!(!id.contains("203") || !id.contains("113"));
}

/// The PC's link key is made once, kept with the secret store (DPAPI on
/// the PC) and never shown in debug output.
#[tokio::test]
async fn the_pc_link_key_is_kept_and_never_shown() {
    let secrets = MemorySecretStore::default();
    let a = LinkKey::load_or_create(&secrets).await.unwrap();
    let b = LinkKey::load_or_create(&secrets).await.unwrap();
    assert_eq!(a.public(), b.public());
    let stored = secrets
        .get(&SecretName::new(SECRET).unwrap())
        .await
        .unwrap()
        .unwrap();
    let seed = stored.expose().trim().to_owned();
    assert_eq!(seed.len(), 64);
    let shown = format!("{a:?}");
    assert!(!shown.contains(&seed), "{shown}");
    assert!(!format!("{:?}", LinkSecret::new([0xab; 32])).contains("abab"));
}

/// The link's TLS is 1.3 only: a TLS 1.2 client gets no session.
#[tokio::test]
async fn the_link_refuses_tls_1_2() {
    let pc = LinkKey::generate();
    let server = server_tls(&pc, PhoneKeys::default()).unwrap();
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let client = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS12])
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Pinned {
            fingerprint: "0".repeat(64),
            provider,
        }))
        .with_no_client_auth();
    let (a, b) = tokio::io::duplex(1 << 16);
    let accept = tokio::spawn(async move { TlsAcceptor::from(Arc::new(server)).accept(a).await });
    let connect = TlsConnector::from(Arc::new(client))
        .connect(ServerName::try_from("refab").unwrap(), b)
        .await;
    assert!(connect.is_err());
    let accepted = accept.await.unwrap();
    let err = accepted
        .expect_err("the server refuses TLS 1.2")
        .to_string();
    assert!(
        err.contains("Tls12NotOfferedOrEnabled") || err.to_lowercase().contains("version"),
        "{err}"
    );
}

fn phones() -> (Phones, Arc<FixedClock>, Arc<MemorySecretStore>) {
    let clock = Arc::new(FixedClock::new(
        Timestamp::from_unix_seconds(1_790_000_000).unwrap(),
    ));
    let secrets = Arc::new(MemorySecretStore::default());
    let phones = Phones::new(
        secrets.clone(),
        clock.clone(),
        Arc::new(Connections::default()),
    );
    (phones, clock, secrets)
}

/// A new phone starts without remote access; turned on, it ends once the
/// phone has not connected for 30 days (W-11: no timer of its own; being
/// seen keeps it, below) and a person can turn it on again. Turning it off or
/// removing the phone cuts it at once.
#[tokio::test]
async fn remote_access_ends_after_30_days_not_connected() {
    let (phones, clock, _) = phones();
    let cut: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
    let seen = cut.clone();
    phones.on_cut(Arc::new(move |id: &str| {
        seen.lock().unwrap().push(id.to_owned())
    }));
    let (info, _cred, secret) = phones
        .add_with_link("Pixel 8", Some([3; 32]))
        .await
        .unwrap();
    assert!(secret.is_some());
    assert!(info.link_key && !info.remote && !info.remote_lapsed);
    assert!(phones.remote_phones().await.unwrap().is_empty());

    let on = phones
        .set_remote(&info.phone_id, true)
        .await
        .unwrap()
        .unwrap();
    assert!(on.remote);
    let remote = phones.remote_phones().await.unwrap();
    assert_eq!(remote.len(), 1);
    assert_eq!(remote[0].link_key, [3; 32]);

    clock.advance(REMOTE_LAPSE_S - 60);
    assert_eq!(phones.remote_phones().await.unwrap().len(), 1, "not yet");
    clock.advance(120);
    assert!(phones.remote_phones().await.unwrap().is_empty(), "lapsed");
    let row = phones.list().await.unwrap().remove(0);
    assert!(!row.remote && row.remote_lapsed);

    let again = phones
        .set_remote(&info.phone_id, true)
        .await
        .unwrap()
        .unwrap();
    assert!(again.remote && !again.remote_lapsed);
    assert_eq!(phones.remote_phones().await.unwrap().len(), 1);

    phones.set_remote(&info.phone_id, false).await.unwrap();
    assert!(phones.remote_phones().await.unwrap().is_empty());
    assert_eq!(*cut.lock().unwrap(), vec![info.phone_id.clone()]);
    phones.set_remote(&info.phone_id, true).await.unwrap();
    assert!(phones.remove(&info.phone_id).await.unwrap());
    assert_eq!(cut.lock().unwrap().len(), 2, "removing cuts too");

    // Without a link key, it cannot be turned on.
    let (old, _, none) = phones.add_with_link("Old", None).await.unwrap();
    assert!(none.is_none() && !old.link_key);
    let still = phones
        .set_remote(&old.phone_id, true)
        .await
        .unwrap()
        .unwrap();
    assert!(!still.remote);
    assert!(phones.remote_phones().await.unwrap().is_empty());
}

/// Being seen keeps remote access: the 30 days count from the last
/// request.
#[tokio::test]
async fn being_seen_keeps_remote_access() {
    let (phones, clock, _) = phones();
    let (info, cred, _) = phones
        .add_with_link("Pixel 8", Some([3; 32]))
        .await
        .unwrap();
    phones.set_remote(&info.phone_id, true).await.unwrap();
    for _ in 0..3 {
        clock.advance(REMOTE_LAPSE_S - 3600);
        phones.verify(cred.expose(), None).await.unwrap();
    }
    assert_eq!(phones.remote_phones().await.unwrap().len(), 1);
}

/// The first remote connection and each new network are told; networks are
/// kept as keyed hashes only (at most 16), never as addresses.
#[tokio::test]
async fn new_networks_are_noted_as_hashes() {
    let (phones, _, secrets) = phones();
    let (info, _, secret) = phones
        .add_with_link("Pixel 8", Some([3; 32]))
        .await
        .unwrap();
    let s = secret.unwrap();
    let home = network_id(&s, addr("203.0.113.9:4000"));
    let cafe = network_id(&s, addr("198.51.100.20:4000"));
    assert_eq!(
        phones.note_network(&info.phone_id, &home).await.unwrap(),
        (true, true)
    );
    assert_eq!(
        phones.note_network(&info.phone_id, &home).await.unwrap(),
        (false, false)
    );
    assert_eq!(
        phones.note_network(&info.phone_id, &cafe).await.unwrap(),
        (false, true)
    );
    assert_eq!(
        phones.note_network(&info.phone_id, &home).await.unwrap(),
        (false, false)
    );
    for i in 0..20u8 {
        let other = network_id(&s, addr(&format!("192.0.{i}.1:1")));
        phones.note_network(&info.phone_id, &other).await.unwrap();
    }
    // Home was pushed out by 20 newer networks.
    assert_eq!(
        phones.note_network(&info.phone_id, &home).await.unwrap(),
        (false, true)
    );
    let stored: Secret = secrets
        .get(&SecretName::new(crate::pairing::phones::SECRET).unwrap())
        .await
        .unwrap()
        .unwrap();
    let blob = stored.expose();
    assert!(!blob.contains("203.0.113") && !blob.contains("198.51.100"));
    let v: serde_json::Value = serde_json::from_str(blob).unwrap();
    let nets = v.to_string().matches(&home).count();
    assert_eq!(nets, 1);
}

/// Phones paired before the link (records without its fields) read as
/// having no link key and no remote access.
#[tokio::test]
async fn phones_paired_before_the_link_have_no_remote_access() {
    let (phones, _, secrets) = phones();
    let (info, _, _) = phones
        .add_with_link("Pixel 8", Some([3; 32]))
        .await
        .unwrap();
    phones.set_remote(&info.phone_id, true).await.unwrap();
    let name = SecretName::new(crate::pairing::phones::SECRET).unwrap();
    let blob = secrets.get(&name).await.unwrap().unwrap();
    let mut v: serde_json::Value = serde_json::from_str(blob.expose()).unwrap();
    let rec = &mut v["phones"][0];
    for k in [
        "link_key",
        "link_secret",
        "remote",
        "remote_on_at",
        "networks",
    ] {
        rec.as_object_mut().unwrap().remove(k);
    }
    secrets
        .put(&name, &Secret::new(v.to_string()))
        .await
        .unwrap();
    let (fresh, _, _) = {
        let clock = Arc::new(FixedClock::new(
            Timestamp::from_unix_seconds(1_790_000_000).unwrap(),
        ));
        (
            Phones::new(secrets.clone(), clock, Arc::new(Connections::default())),
            (),
            (),
        )
    };
    let row = fresh.list().await.unwrap().remove(0);
    assert!(!row.link_key && !row.remote && !row.remote_lapsed);
    assert!(fresh.remote_phones().await.unwrap().is_empty());
}

/// R-04: the PC publishes only addresses a phone accepts. A phone refuses
/// a whole PC record with one address that is not global unicast, so a
/// router behind carrier NAT (its "external" address in 100.64/10, from
/// UPnP or NAT-PMP), a router behind another router (a private one), or a
/// STUN server answering a private address took the link down for every
/// phone, IPv6 and the other addresses included.
#[test]
fn only_addresses_a_phone_accepts_are_published() {
    use crate::remote::{AddrKind, publishable};
    use refab_remote_link::{LinkSecret, PcRecord, is_global, open_pc, seal_pc};
    let found = vec![
        (AddrKind::Ipv6, addr("[2001:db8::5]:47102")),
        (AddrKind::Mapped, addr("100.64.12.7:47102")),
        (AddrKind::Mapped, addr("192.168.1.20:47102")),
        (AddrKind::Ipv4, addr("127.0.0.1:47102")),
        (AddrKind::Ipv4, addr("203.0.113.5:0")),
        (AddrKind::Ipv4, addr("203.0.113.5:47102")),
        (AddrKind::Ipv4, addr("203.0.113.5:47102")),
    ];
    let published = publishable(found, is_global);
    assert_eq!(
        published,
        vec![
            (AddrKind::Ipv6, addr("[2001:db8::5]:47102")),
            (AddrKind::Ipv4, addr("203.0.113.5:47102")),
        ]
    );
    // And the phone opens the record made of them.
    let s = LinkSecret::new([3; 32]);
    let record = PcRecord {
        addrs: published.iter().map(|(_, a)| *a).collect(),
        at: 1_790_000_000,
    };
    let txt = seal_pc(&s.derive(), &record, [0; 12]);
    assert_eq!(open_pc(&s.derive(), &txt, 1_790_000_000), Ok(record));
}

/// R-04: a knock record is acted on once. It stays valid while its `at`
/// is within 120 s of the PC's clock either way, 240 s in all; the PC
/// remembered its nonce for only 120 s, so the same record, still in the
/// DHT, started a second burst of knocks toward the phone's addresses.
#[test]
fn a_knock_record_is_acted_on_once_while_it_is_valid() {
    use crate::remote::knock_records_seen;
    use refab_remote_link::{KnockRecord, LinkSecret, open_knock, seal_knock};
    let s = LinkSecret::new([4; 32]);
    let now = 1_790_000_000;
    let record = KnockRecord {
        addrs: vec![addr("198.51.100.7:4000")],
        nonce: [9; 16],
        at: now + 120,
    };
    let txt = seal_knock(&s.derive(), &record, [1; 12]);
    let mut seen = knock_records_seen();
    let first = open_knock(&s.derive(), &txt, now).unwrap();
    assert!(seen.check(first.nonce, now));
    for later in [now + 121, now + 200, now + 240] {
        let again = open_knock(&s.derive(), &txt, later).expect("still valid");
        assert!(
            !seen.check(again.nonce, later),
            "acted on again at +{}",
            later - now
        );
    }
    assert!(open_knock(&s.derive(), &txt, now + 241).is_err());
}

/// Eight good addresses are kept even when bad ones come first.
#[test]
fn bad_addresses_do_not_crowd_out_good_ones() {
    use crate::remote::{AddrKind, publishable};
    use refab_remote_link::is_global;
    let mut found: Vec<(AddrKind, SocketAddr)> = (0..8)
        .map(|i| (AddrKind::Mapped, addr(&format!("10.0.0.{i}:47102"))))
        .collect();
    found.extend((0..8).map(|i| (AddrKind::Ipv4, addr(&format!("203.0.113.{i}:47102")))));
    let published = publishable(found, is_global);
    assert_eq!(published.len(), 8);
    assert!(published.iter().all(|(_, a)| is_global(a.ip())));
}
