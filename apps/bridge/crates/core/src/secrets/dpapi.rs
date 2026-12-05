//! Windows DPAPI (`CryptProtectData`, `CryptUnprotectData`) in the current
//! user's scope: only the same Windows user on the same PC can decrypt.
//!
//! FFI: `unsafe` is allowed in this module only. Each block says why it is
//! sound.
#![allow(unsafe_code)]

use std::slice;

use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows::core::PCWSTR;
use zeroize::{Zeroize, Zeroizing};

use super::{Protector, SecretError};

/// Extra entropy bound into every blob. It binds the blobs to Refab, so
/// they cannot be confused with another program's DPAPI blobs. It is not a
/// secret (it is in this open-source binary) and does not protect against
/// code running as the same Windows user: any such program can pass it too.
const ENTROPY: &[u8] = b"refab-bridge secret store v1";

/// DPAPI, user scope, no UI.
#[derive(Clone, Copy, Debug, Default)]
pub struct Dpapi;

impl Dpapi {
    /// The protector.
    pub fn new() -> Self {
        Dpapi
    }
}

fn blob(bytes: &[u8]) -> Result<CRYPT_INTEGER_BLOB, String> {
    let len = u32::try_from(bytes.len()).map_err(|_| "secret too large".to_owned())?;
    Ok(CRYPT_INTEGER_BLOB {
        cbData: len,
        // DPAPI only reads input blobs; the pointer is never written through.
        pbData: bytes.as_ptr().cast_mut(),
    })
}

/// Copy an output blob out and free it (zeroing it first when it held plain
/// text).
///
/// # Safety
/// `out` must be a blob DPAPI filled (allocated with `LocalAlloc`), not yet
/// freed.
unsafe fn take(out: CRYPT_INTEGER_BLOB, wipe: bool) -> Zeroizing<Vec<u8>> {
    if out.pbData.is_null() {
        return Zeroizing::new(Vec::new());
    }
    // SAFETY: DPAPI returned `cbData` bytes at `pbData`, valid until freed.
    let data = unsafe { slice::from_raw_parts_mut(out.pbData, out.cbData as usize) };
    let copy = Zeroizing::new(data.to_vec());
    if wipe {
        data.zeroize();
    }
    // SAFETY: the buffer was allocated by DPAPI with LocalAlloc and is freed
    // once, here; `data` is not used after this.
    unsafe {
        LocalFree(Some(HLOCAL(out.pbData.cast())));
    }
    copy
}

impl Protector for Dpapi {
    fn protect(&self, plain: &[u8]) -> Result<Vec<u8>, SecretError> {
        let input = blob(plain).map_err(SecretError::Protect)?;
        let entropy = blob(ENTROPY).map_err(SecretError::Protect)?;
        let mut out = CRYPT_INTEGER_BLOB::default();
        // SAFETY: `input` and `entropy` point at live slices for the whole
        // call; `out` is a valid place for DPAPI to write its result.
        unsafe {
            CryptProtectData(
                &input,
                PCWSTR::null(),
                Some(&entropy as *const CRYPT_INTEGER_BLOB),
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        }
        .map_err(|e| SecretError::Protect(format!("DPAPI error {:#010x}", e.code().0)))?;
        // SAFETY: CryptProtectData succeeded and filled `out`.
        let sealed = unsafe { take(out, false) };
        Ok(sealed.to_vec())
    }

    fn unprotect(&self, sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>, SecretError> {
        let input = blob(sealed).map_err(SecretError::Unprotect)?;
        let entropy = blob(ENTROPY).map_err(SecretError::Unprotect)?;
        let mut out = CRYPT_INTEGER_BLOB::default();
        // SAFETY: as in `protect`; no description is asked for.
        unsafe {
            CryptUnprotectData(
                &input,
                None,
                Some(&entropy as *const CRYPT_INTEGER_BLOB),
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        }
        .map_err(|e| SecretError::Unprotect(format!("DPAPI error {:#010x}", e.code().0)))?;
        // SAFETY: CryptUnprotectData succeeded and filled `out` with the
        // plain text, which is wiped before it is freed.
        Ok(unsafe { take(out, true) })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use refab_protocol::{PrinterId, Secret};

    use super::*;
    use crate::secrets::{AccessCodeStore, ProtectedAccessCodeStore};

    /// Windows CI (`bridge-windows`, `just test-bridge`): a real DPAPI round trip.
    #[test]
    fn dpapi_round_trip() {
        let dpapi = Dpapi::new();
        let plain = b"access-code-1234 and a device key";
        let sealed = dpapi.protect(plain).unwrap();
        assert_ne!(sealed.as_slice(), plain.as_slice());
        assert!(
            !sealed.windows(plain.len()).any(|w| w == plain),
            "the blob must not contain the plain text"
        );
        assert_eq!(dpapi.unprotect(&sealed).unwrap().as_slice(), plain);

        let mut damaged = sealed.clone();
        let last = damaged.len() - 1;
        damaged[last] ^= 0xff;
        assert!(dpapi.unprotect(&damaged).is_err());
        assert!(dpapi.unprotect(b"not a blob").is_err());
    }

    #[test]
    fn dpapi_access_code_store_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let store = ProtectedAccessCodeStore::new(dir.path(), Arc::new(Dpapi::new()));
        let printer = PrinterId::parse("prn_01JD7X8K3M5N6P7Q8R9S0T1V2W").unwrap();
        store.set(&printer, &Secret::new("BAMBU-1234")).unwrap();
        assert_eq!(store.get(&printer).unwrap().unwrap().expose(), "BAMBU-1234");
    }
}
