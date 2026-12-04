//! Where the PC's record and the phone's knock meet (remote-link.md, "DHT
//! records"): the Mainline DHT through pkarr, DHT only. The tests use the
//! in-memory stand-in.
//!
//! Both sides name a record by the Ed25519 seed its key is derived from
//! (`seed_pc(h)`, `seed_knock(m)`); the value is the sealed TXT text.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;
use std::time::Duration;

use pkarr::dns::rdata::{RData, TXT};
use pkarr::{Client, Keypair, ResolvePolicy, SignedPacket};
use refab_remote_link::TXT_NAME;

/// A boxed future, so the trait stays object safe.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Publish and look up one TXT value per seed.
pub trait Rendezvous: Send + Sync + 'static {
    /// The value published under the key of `seed`, if any.
    fn lookup<'a>(&'a self, seed: &'a [u8; 32]) -> BoxFuture<'a, Option<String>>;
    /// Publish `value` under the key of `seed`.
    fn publish<'a>(&'a self, seed: &'a [u8; 32], value: String) -> BoxFuture<'a, ()>;
}

/// How long a record lives in the DHT's view (the knock's slot).
const TTL_S: u32 = 300;

/// A TXT character-string holds at most 255 bytes: the writer splits.
const CHUNK: usize = 255;

/// The Mainline DHT through pkarr: no HTTP relays, mainline's default
/// bootstrap nodes (they only introduce DHT nodes).
pub struct DhtRendezvous {
    client: Client,
}

impl DhtRendezvous {
    /// A DHT-only client. Call inside the runtime.
    pub fn new() -> Result<Self, pkarr::errors::BuildError> {
        let client = Client::builder()
            .no_relays()
            .dht_request_timeout(Duration::from_secs(8))
            .build()?;
        Ok(DhtRendezvous { client })
    }
}

/// The sealed value of the `_refab` TXT record in `packet`, strings joined in order.
fn txt_value(packet: &SignedPacket) -> Option<String> {
    packet
        .resource_records(TXT_NAME)
        .find_map(|rr| match &rr.rdata {
            RData::TXT(t) => String::try_from(t.clone()).ok(),
            _ => None,
        })
}

impl Rendezvous for DhtRendezvous {
    fn lookup<'a>(&'a self, seed: &'a [u8; 32]) -> BoxFuture<'a, Option<String>> {
        Box::pin(async move {
            let key = Keypair::from_secret_key(seed).public_key();
            let packet = self
                .client
                .resolve(&key, ResolvePolicy::NetworkOnly)
                .await
                .ok()?;
            txt_value(&packet)
        })
    }

    fn publish<'a>(&'a self, seed: &'a [u8; 32], value: String) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            let keypair = Keypair::from_secret_key(seed);
            let mut txt = TXT::new();
            for chunk in value.as_bytes().chunks(CHUNK) {
                // base64url is ASCII, so every chunk is a whole str.
                let Ok(s) = std::str::from_utf8(chunk) else {
                    return;
                };
                if txt.add_string(s).is_err() {
                    return;
                }
            }
            let Ok(name) = pkarr::dns::Name::new(TXT_NAME) else {
                return;
            };
            let Ok(packet) = SignedPacket::builder().txt(name, txt, TTL_S).sign(&keypair) else {
                return;
            };
            let _ = self.client.publish(&packet).await;
        })
    }
}

/// An in-memory rendezvous shared by a test's phone and fake PC.
#[derive(Default)]
pub struct MemoryRendezvous {
    values: Mutex<HashMap<[u8; 32], String>>,
}

impl MemoryRendezvous {
    /// Every value, by seed (tests read the knock here).
    pub fn get(&self, seed: &[u8; 32]) -> Option<String> {
        self.values
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(seed)
            .cloned()
    }

    /// Store a value.
    pub fn put(&self, seed: [u8; 32], value: String) {
        self.values
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(seed, value);
    }
}

impl Rendezvous for MemoryRendezvous {
    fn lookup<'a>(&'a self, seed: &'a [u8; 32]) -> BoxFuture<'a, Option<String>> {
        Box::pin(async move { self.get(seed) })
    }

    fn publish<'a>(&'a self, seed: &'a [u8; 32], value: String) -> BoxFuture<'a, ()> {
        Box::pin(async move { self.put(*seed, value) })
    }
}
