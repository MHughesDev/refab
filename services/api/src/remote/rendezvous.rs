//! Where the PC and the phone find each other: the Mainline DHT through
//! pkarr, DHT only (no HTTP relays, no other server), behind a trait so the
//! tests use an in-memory stand-in.
//!
//! A record is one TXT record `_refab` in a pkarr packet signed by the
//! Ed25519 key whose seed the caller derived (`seed_pc(h)`,
//! `seed_knock(m)`). The value is split into character-strings of 255
//! bytes; a reader joins them.

use std::collections::HashMap;
use std::sync::Mutex;

use async_trait::async_trait;
use refab_remote_link::{MAX_TXT, TXT_NAME};

/// Publish and look up one record by the seed of its key.
#[async_trait]
pub trait Rendezvous: Send + Sync + 'static {
    /// Publish `txt` under the key made from `seed`.
    async fn publish(&self, seed: [u8; 32], txt: String) -> Result<(), String>;
    /// The record under the key made from `seed`, if any.
    async fn resolve(&self, seed: [u8; 32]) -> Option<String>;
}

/// The Mainline DHT through pkarr (DHT only).
pub struct Dht {
    client: pkarr::Client,
}

impl Dht {
    /// A DHT client (bootstrapped from mainline's default nodes; no relays).
    pub fn new() -> Result<Self, String> {
        let client = pkarr::Client::builder()
            .no_relays()
            .build()
            .map_err(|e| format!("cannot start the DHT client: {e}"))?;
        Ok(Dht { client })
    }
}

/// How long DHT nodes keep a record (seconds).
const TTL: u32 = 300;

#[async_trait]
impl Rendezvous for Dht {
    async fn publish(&self, seed: [u8; 32], txt: String) -> Result<(), String> {
        let keypair = pkarr::Keypair::from_secret_key(&seed);
        let mut record = pkarr::dns::rdata::TXT::new();
        let mut rest = txt.as_str();
        while !rest.is_empty() {
            // base64url is ASCII: any byte index is a character boundary.
            let (chunk, tail) = rest.split_at(rest.len().min(255));
            record
                .add_string(chunk)
                .map_err(|e| format!("cannot build the record: {e}"))?;
            rest = tail;
        }
        let name = pkarr::dns::Name::new_unchecked(TXT_NAME);
        let packet = pkarr::SignedPacket::builder()
            .txt(name, record, TTL)
            .sign(&keypair)
            .map_err(|e| format!("cannot sign the record: {e}"))?;
        self.client
            .publish(&packet)
            .await
            .map(|_| ())
            .map_err(|e| format!("cannot publish to the DHT: {e}"))
    }

    async fn resolve(&self, seed: [u8; 32]) -> Option<String> {
        let keypair = pkarr::Keypair::from_secret_key(&seed);
        let packet = self
            .client
            .resolve(&keypair.public_key(), pkarr::ResolvePolicy::NetworkOnly)
            .await
            .ok()?;
        packet
            .resource_records(TXT_NAME)
            .find_map(|rr| match &rr.rdata {
                pkarr::dns::rdata::RData::TXT(txt) => {
                    let s = String::try_from(txt.clone()).ok()?;
                    (s.len() <= MAX_TXT).then_some(s)
                }
                _ => None,
            })
    }
}

/// An in-memory DHT stand-in for tests.
#[derive(Default)]
pub struct Memory {
    records: Mutex<HashMap<[u8; 32], String>>,
}

impl Memory {
    /// How many records it holds.
    pub fn len(&self) -> usize {
        self.records.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    /// It holds none.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The record under `seed`, as stored.
    pub fn get(&self, seed: &[u8; 32]) -> Option<String> {
        self.records
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(seed)
            .cloned()
    }
}

#[async_trait]
impl Rendezvous for Memory {
    async fn publish(&self, seed: [u8; 32], txt: String) -> Result<(), String> {
        self.records
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(seed, txt);
        Ok(())
    }

    async fn resolve(&self, seed: [u8; 32]) -> Option<String> {
        self.get(&seed)
    }
}
