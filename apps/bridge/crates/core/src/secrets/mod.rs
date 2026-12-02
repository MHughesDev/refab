//! The bridge's secret store (architecture part `dpapi`; CLAUDE.md rule 5).
//!
//! Two secrets live on the bridge:
//! - the **device identity** (the Ed25519 device key, the device ID and the
//!   approval-token keys pinned at pairing), behind the cloud link's
//!   [`DeviceKeyStore`] trait: [`ProtectedKeyStore`];
//! - **printer access codes** (relayed once in `printer.add`, or typed into
//!   the tray), behind [`AccessCodeStore`]: [`ProtectedAccessCodeStore`].
//!
//! Both write only what a [`Protector`] returns. On Windows that is DPAPI
//! ([`Dpapi`], `CryptProtectData` in the user's scope), so the files are
//! readable only by the same Windows user on the same PC. Plain text exists
//! only in memory, in buffers that are zeroed when dropped, and never in a
//! log: errors name the file, never its content, and [`Secret`] prints
//! `<redacted>`. [`MemoryAccessCodeStore`] is for tests.

#[cfg(windows)]
mod dpapi;

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use refab_link::{DeviceIdentity, DeviceKey, DeviceKeyStore, StoreError};
use refab_protocol::token::TokenKeySet;
use refab_protocol::{DeviceId, PrinterId, Secret};
use zeroize::Zeroizing;

#[cfg(windows)]
pub use dpapi::Dpapi;

use crate::persist::write_atomic;

/// A secret store failed. Never holds the secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SecretError {
    /// Encrypting failed (the OS refused).
    Protect(String),
    /// Decrypting failed: another user, another PC, or a damaged file.
    Unprotect(String),
    /// The decrypted content is not what the store wrote.
    Corrupt(&'static str),
    /// Reading or writing the file failed.
    Io(String),
}

impl fmt::Display for SecretError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SecretError::Protect(e) => write!(f, "cannot encrypt the secret: {e}"),
            SecretError::Unprotect(e) => write!(f, "cannot decrypt the secret: {e}"),
            SecretError::Corrupt(what) => write!(f, "the stored secret is damaged: {what}"),
            SecretError::Io(e) => write!(f, "secret file: {e}"),
        }
    }
}

impl std::error::Error for SecretError {}

fn io_error(path: &Path, e: io::Error) -> SecretError {
    // The path is under the bridge data folder; it names the printer at
    // most, never the secret.
    SecretError::Io(format!("{}: {}", path.display(), e.kind()))
}

/// Encrypts secrets for storage at rest.
pub trait Protector: Send + Sync + 'static {
    /// Encrypt `plain`.
    fn protect(&self, plain: &[u8]) -> Result<Vec<u8>, SecretError>;
    /// Decrypt what [`Protector::protect`] returned.
    fn unprotect(&self, sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>, SecretError>;
}

/// The platform's protector: DPAPI on Windows. `None` elsewhere (the bridge
/// ships on Windows only, v1); a caller there must not store secrets.
pub fn platform_protector() -> Option<Arc<dyn Protector>> {
    #[cfg(windows)]
    {
        Some(Arc::new(Dpapi::new()))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

fn read_sealed(
    protector: &dyn Protector,
    path: &Path,
) -> Result<Option<Zeroizing<Vec<u8>>>, SecretError> {
    match fs::read(path) {
        Ok(sealed) => protector.unprotect(&sealed).map(Some),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io_error(path, e)),
    }
}

fn write_sealed(protector: &dyn Protector, path: &Path, plain: &[u8]) -> Result<(), SecretError> {
    let sealed = protector.protect(plain)?;
    write_atomic(path, &sealed).map_err(|e| io_error(path, e))
}

fn remove(path: &Path) -> Result<(), SecretError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(io_error(path, e)),
    }
}

// ------------------------------------------------------------ device key

const IDENTITY_HEADER: &str = "refab-device-identity v1";

fn hex_encode(bytes: &[u8]) -> Zeroizing<String> {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = Zeroizing::new(String::with_capacity(bytes.len() * 2));
    for b in bytes {
        s.push(HEX[usize::from(b >> 4)] as char);
        s.push(HEX[usize::from(b & 15)] as char);
    }
    s
}

fn hex_decode_32(s: &str) -> Option<Zeroizing<[u8; 32]>> {
    let bytes = s.as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let nibble = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    let mut out = Zeroizing::new([0u8; 32]);
    for (i, pair) in bytes.chunks_exact(2).enumerate() {
        out[i] = (nibble(pair[0])? << 4) | nibble(pair[1])?;
    }
    Some(out)
}

/// The plain text of a stored identity: a header line, the device ID, the
/// key (hex) and the pinned key set (JSON), one per line.
fn encode_identity(identity: &DeviceIdentity) -> Zeroizing<Vec<u8>> {
    let key = identity.key.to_secret_bytes();
    let key_hex = hex_encode(key.as_ref());
    let keys = serde_json::to_string(&identity.token_keys).expect("a key set serializes");
    let mut plain = Zeroizing::new(Vec::with_capacity(256 + keys.len()));
    for part in [
        IDENTITY_HEADER,
        identity.device_id.as_str(),
        key_hex.as_str(),
        keys.as_str(),
    ] {
        plain.extend_from_slice(part.as_bytes());
        plain.push(b'\n');
    }
    plain
}

fn decode_identity(plain: &[u8]) -> Result<DeviceIdentity, SecretError> {
    let text = std::str::from_utf8(plain).map_err(|_| SecretError::Corrupt("not text"))?;
    let mut parts = text.splitn(4, '\n');
    if parts.next() != Some(IDENTITY_HEADER) {
        return Err(SecretError::Corrupt("unknown format"));
    }
    let device_id = parts
        .next()
        .and_then(|s| DeviceId::parse(s).ok())
        .ok_or(SecretError::Corrupt("device ID"))?;
    let key = parts
        .next()
        .and_then(hex_decode_32)
        .ok_or(SecretError::Corrupt("device key"))?;
    let token_keys: TokenKeySet = parts
        .next()
        .and_then(|s| serde_json::from_str(s.trim_end_matches('\n')).ok())
        .ok_or(SecretError::Corrupt("token keys"))?;
    Ok(DeviceIdentity {
        device_id,
        key: DeviceKey::from_secret_bytes(&key),
        token_keys,
    })
}

/// The device identity in one file, encrypted by a [`Protector`] (DPAPI in
/// the bridge). Implements the cloud link's [`DeviceKeyStore`].
pub struct ProtectedKeyStore {
    path: PathBuf,
    protector: Arc<dyn Protector>,
}

impl fmt::Debug for ProtectedKeyStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProtectedKeyStore")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl ProtectedKeyStore {
    /// The store at `path` (normally `<data>/secrets/device.bin`).
    pub fn new(path: impl Into<PathBuf>, protector: Arc<dyn Protector>) -> Self {
        ProtectedKeyStore {
            path: path.into(),
            protector,
        }
    }

    /// The file it writes.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

fn store_error(e: SecretError) -> StoreError {
    StoreError(e.to_string())
}

impl DeviceKeyStore for ProtectedKeyStore {
    fn load(&self) -> Result<Option<DeviceIdentity>, StoreError> {
        match read_sealed(self.protector.as_ref(), &self.path).map_err(store_error)? {
            None => Ok(None),
            Some(plain) => decode_identity(&plain).map(Some).map_err(store_error),
        }
    }

    fn save(&self, identity: &DeviceIdentity) -> Result<(), StoreError> {
        let plain = encode_identity(identity);
        write_sealed(self.protector.as_ref(), &self.path, &plain).map_err(store_error)
    }

    fn clear(&self) -> Result<(), StoreError> {
        remove(&self.path).map_err(store_error)
    }
}

// ------------------------------------------------------------ access codes

/// Where printer access codes live. Codes are never logged and never sent
/// back to the cloud.
pub trait AccessCodeStore: Send + Sync + 'static {
    /// The code for `printer`, if one was stored.
    fn get(&self, printer: &PrinterId) -> Result<Option<Secret>, SecretError>;
    /// Store (or replace) the code for `printer`.
    fn set(&self, printer: &PrinterId, code: &Secret) -> Result<(), SecretError>;
    /// Forget the code for `printer`.
    fn remove(&self, printer: &PrinterId) -> Result<(), SecretError>;
}

/// One encrypted file per printer, `<dir>/<printer_id>.bin`.
pub struct ProtectedAccessCodeStore {
    dir: PathBuf,
    protector: Arc<dyn Protector>,
}

impl fmt::Debug for ProtectedAccessCodeStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProtectedAccessCodeStore")
            .field("dir", &self.dir)
            .finish_non_exhaustive()
    }
}

impl ProtectedAccessCodeStore {
    /// The store in `dir` (normally `<data>/secrets/access_codes`).
    pub fn new(dir: impl Into<PathBuf>, protector: Arc<dyn Protector>) -> Self {
        ProtectedAccessCodeStore {
            dir: dir.into(),
            protector,
        }
    }

    fn path(&self, printer: &PrinterId) -> PathBuf {
        self.dir.join(format!("{}.bin", printer.as_str()))
    }
}

impl AccessCodeStore for ProtectedAccessCodeStore {
    fn get(&self, printer: &PrinterId) -> Result<Option<Secret>, SecretError> {
        match read_sealed(self.protector.as_ref(), &self.path(printer))? {
            None => Ok(None),
            Some(plain) => {
                let text = std::str::from_utf8(&plain)
                    .map_err(|_| SecretError::Corrupt("access code is not text"))?;
                Ok(Some(Secret::new(text)))
            }
        }
    }

    fn set(&self, printer: &PrinterId, code: &Secret) -> Result<(), SecretError> {
        write_sealed(
            self.protector.as_ref(),
            &self.path(printer),
            code.expose().as_bytes(),
        )
    }

    fn remove(&self, printer: &PrinterId) -> Result<(), SecretError> {
        remove(&self.path(printer))
    }
}

/// Access codes in memory only. For tests.
#[derive(Default)]
pub struct MemoryAccessCodeStore {
    codes: Mutex<BTreeMap<PrinterId, Secret>>,
}

impl MemoryAccessCodeStore {
    /// Empty.
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<PrinterId, Secret>> {
        self.codes.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl AccessCodeStore for MemoryAccessCodeStore {
    fn get(&self, printer: &PrinterId) -> Result<Option<Secret>, SecretError> {
        Ok(self.lock().get(printer).cloned())
    }

    fn set(&self, printer: &PrinterId, code: &Secret) -> Result<(), SecretError> {
        self.lock().insert(printer.clone(), code.clone());
        Ok(())
    }

    fn remove(&self, printer: &PrinterId) -> Result<(), SecretError> {
        self.lock().remove(printer);
        Ok(())
    }
}

/// A stand-in protector for tests on any OS: it only scrambles (XOR) the
/// bytes behind a marker, so a test can check that the store writes what the
/// protector returns and never the plain text. It is not encryption and is
/// compiled only for tests.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct TestOnlyScrambler;

#[cfg(test)]
impl Protector for TestOnlyScrambler {
    fn protect(&self, plain: &[u8]) -> Result<Vec<u8>, SecretError> {
        let mut out = b"TEST-ONLY:".to_vec();
        out.extend(plain.iter().map(|b| b ^ 0x5a));
        Ok(out)
    }

    fn unprotect(&self, sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>, SecretError> {
        let body = sealed
            .strip_prefix(b"TEST-ONLY:")
            .ok_or_else(|| SecretError::Unprotect("not sealed by this protector".into()))?;
        Ok(Zeroizing::new(body.iter().map(|b| b ^ 0x5a).collect()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use refab_protocol::ids::KeyId;
    use refab_protocol::token::TokenSigner;

    fn identity() -> DeviceIdentity {
        let signer =
            TokenSigner::from_secret_bytes(KeyId::parse("test-only-key-1").unwrap(), &[7; 32]);
        DeviceIdentity {
            device_id: DeviceId::parse("dev_01JD7X8K3M5N6P7Q8R9S0T1V2W").unwrap(),
            key: DeviceKey::generate().unwrap(),
            token_keys: TokenKeySet {
                keys: vec![signer.public_key()],
            },
        }
    }

    fn printer() -> PrinterId {
        PrinterId::parse("prn_01JD7X8K3M5N6P7Q8R9S0T1V2W").unwrap()
    }

    #[test]
    fn key_store_round_trip_writes_only_sealed_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let store = ProtectedKeyStore::new(
            dir.path().join("secrets/device.bin"),
            Arc::new(TestOnlyScrambler),
        );
        assert!(store.load().unwrap().is_none());
        let id = identity();
        store.save(&id).unwrap();
        let loaded = store.load().unwrap().unwrap();
        assert_eq!(loaded.device_id, id.device_id);
        assert_eq!(loaded.key.public_key(), id.key.public_key());
        assert_eq!(loaded.token_keys, id.token_keys);

        let on_disk = fs::read(store.path()).unwrap();
        let key_hex = hex_encode(id.key.to_secret_bytes().as_ref());
        let text = String::from_utf8_lossy(&on_disk);
        assert!(!text.contains(key_hex.as_str()));
        assert!(!text.contains(id.device_id.as_str()));
        assert!(format!("{store:?}").contains("device.bin"));

        store.clear().unwrap();
        assert!(store.load().unwrap().is_none());
        store.clear().unwrap();
    }

    #[test]
    fn key_store_refuses_a_damaged_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("device.bin");
        let store = ProtectedKeyStore::new(&path, Arc::new(TestOnlyScrambler));
        fs::write(&path, b"garbage").unwrap();
        assert!(store.load().is_err());
        fs::write(&path, TestOnlyScrambler.protect(b"other v9\n").unwrap()).unwrap();
        assert!(store.load().is_err());
    }

    #[test]
    fn access_code_store_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let store = ProtectedAccessCodeStore::new(dir.path(), Arc::new(TestOnlyScrambler));
        let code = Secret::new("12345678");
        assert_eq!(store.get(&printer()).unwrap(), None);
        store.set(&printer(), &code).unwrap();
        assert_eq!(store.get(&printer()).unwrap().unwrap().expose(), "12345678");
        let file = fs::read(dir.path().join(format!("{}.bin", printer().as_str()))).unwrap();
        assert!(!String::from_utf8_lossy(&file).contains("12345678"));
        store.remove(&printer()).unwrap();
        assert_eq!(store.get(&printer()).unwrap(), None);

        let memory = MemoryAccessCodeStore::new();
        memory.set(&printer(), &code).unwrap();
        assert_eq!(memory.get(&printer()).unwrap(), Some(code));
        memory.remove(&printer()).unwrap();
        assert_eq!(memory.get(&printer()).unwrap(), None);
    }

    #[test]
    fn hex_round_trip() {
        let bytes = [0xabu8; 32];
        let hex = hex_encode(&bytes);
        assert_eq!(*hex_decode_32(&hex).unwrap(), bytes);
        assert!(hex_decode_32("ab").is_none());
        assert!(hex_decode_32(&"zz".repeat(32)).is_none());
    }

    #[test]
    fn platform_protector_is_dpapi_on_windows_only() {
        assert_eq!(platform_protector().is_some(), cfg!(windows));
    }
}
