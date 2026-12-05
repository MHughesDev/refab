//! Windows DPAPI secret store (ADR-0028): each secret is a file
//! `<data>\secrets\<name>.dpapi` holding `CryptProtectData` output for the
//! current Windows user, with the secret's name as extra entropy so a blob
//! cannot be renamed into another secret. Plaintext never touches the disk.

// DPAPI is reachable only through crypt32's C API, so this module needs
// `unsafe` FFI calls (the workspace denies unsafe code by default). Each
// call is a single `unsafe` block with its safety argument next to it.
#![allow(unsafe_code)]

use std::io;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use refab_protocol::Secret;
use windows_sys::Win32::Foundation::{HLOCAL, LocalFree};
use windows_sys::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};

use super::{SecretError, SecretName, SecretStore};

fn blob(data: &[u8]) -> Result<CRYPT_INTEGER_BLOB, SecretError> {
    Ok(CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(data.len()).map_err(|_| SecretError("secret too large".into()))?,
        // DPAPI only reads input blobs; the cast to *mut is what the C API
        // signature asks for.
        pbData: data.as_ptr().cast_mut(),
    })
}

fn entropy(name: &SecretName) -> Vec<u8> {
    format!("refab-secret:{name}").into_bytes()
}

/// Take the bytes DPAPI allocated in `out`, zero and free its buffer.
fn take_output(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    if out.pbData.is_null() {
        return Vec::new();
    }
    let len = out.cbData as usize;
    // SAFETY: on success DPAPI sets `pbData` to a LocalAlloc'd buffer of
    // `cbData` bytes that we own; we copy it, zero it, then free it once.
    unsafe {
        let copy = std::slice::from_raw_parts(out.pbData, len).to_vec();
        std::ptr::write_bytes(out.pbData, 0, len);
        LocalFree(out.pbData.cast::<core::ffi::c_void>() as HLOCAL);
        copy
    }
}

/// Encrypt `plain` for the current Windows user.
pub fn protect(plain: &[u8], entropy: &[u8]) -> Result<Vec<u8>, SecretError> {
    let input = blob(plain)?;
    let extra = blob(entropy)?;
    let mut out = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    // SAFETY: `input` and `extra` point at live slices for the duration of
    // the call; the optional pointers are null as the API allows; `out` is
    // a valid place for DPAPI to write its result.
    let ok = unsafe {
        CryptProtectData(
            &input,
            std::ptr::null(),
            &extra,
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )
    };
    if ok == 0 {
        return Err(SecretError(format!(
            "CryptProtectData failed: {}",
            io::Error::last_os_error()
        )));
    }
    Ok(take_output(out))
}

/// Decrypt a blob made by [`protect`] with the same entropy.
pub fn unprotect(sealed: &[u8], entropy: &[u8]) -> Result<Vec<u8>, SecretError> {
    let input = blob(sealed)?;
    let extra = blob(entropy)?;
    let mut out = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    // SAFETY: as in `protect`; the description out-pointer is null, which
    // the API allows.
    let ok = unsafe {
        CryptUnprotectData(
            &input,
            std::ptr::null_mut(),
            &extra,
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )
    };
    if ok == 0 {
        return Err(SecretError(format!(
            "CryptUnprotectData failed: {}",
            io::Error::last_os_error()
        )));
    }
    Ok(take_output(out))
}

/// Secrets as DPAPI-encrypted files in one folder.
#[derive(Clone, Debug)]
pub struct DpapiSecretStore {
    dir: PathBuf,
}

impl DpapiSecretStore {
    /// A store in `dir` (created if missing).
    pub fn new(dir: &Path) -> Result<Self, SecretError> {
        std::fs::create_dir_all(dir)
            .map_err(|e| SecretError(format!("cannot create {}: {e}", dir.display())))?;
        Ok(DpapiSecretStore {
            dir: dir.to_owned(),
        })
    }

    /// A store in `dir` to read from, creating nothing (the stdio
    /// launcher's `--local-grant`: a missing folder reads as no secret).
    pub fn open_existing(dir: &Path) -> Self {
        DpapiSecretStore {
            dir: dir.to_owned(),
        }
    }

    /// The file a secret lives in.
    pub fn path(&self, name: &SecretName) -> PathBuf {
        self.dir.join(format!("{name}.dpapi"))
    }
}

fn io_error(e: io::Error) -> SecretError {
    SecretError(format!("secret file: {}", e.kind()))
}

#[async_trait]
impl SecretStore for DpapiSecretStore {
    async fn get(&self, name: &SecretName) -> Result<Option<Secret>, SecretError> {
        let path = self.path(name);
        let extra = entropy(name);
        tokio::task::spawn_blocking(move || {
            let sealed = match std::fs::read(&path) {
                Ok(b) => b,
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(io_error(e)),
            };
            let plain = unprotect(&sealed, &extra)?;
            String::from_utf8(plain)
                .map(|s| Some(Secret::new(s)))
                .map_err(|_| SecretError("stored secret is not UTF-8".into()))
        })
        .await
        .map_err(|_| SecretError("secret task failed".into()))?
    }

    async fn put(&self, name: &SecretName, value: &Secret) -> Result<(), SecretError> {
        let sealed = protect(value.expose().as_bytes(), &entropy(name))?;
        let path = self.path(name);
        let part = path.with_extension("part");
        tokio::task::spawn_blocking(move || {
            std::fs::write(&part, &sealed).map_err(io_error)?;
            std::fs::rename(&part, &path).map_err(io_error)
        })
        .await
        .map_err(|_| SecretError("secret task failed".into()))?
    }

    async fn delete(&self, name: &SecretName) -> Result<bool, SecretError> {
        match tokio::fs::remove_file(self.path(name)).await {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(io_error(e)),
        }
    }
}
