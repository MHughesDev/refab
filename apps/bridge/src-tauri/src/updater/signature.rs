//! The update signature (`releases.md`, "Updates"): minisign (Ed25519), as
//! `tauri signer sign` writes it. The public key (`tauri.conf.json`,
//! `plugins.updater.pubkey`) and each `.sig` are the minisign text files,
//! base64-encoded once more.
//!
//! The updater checks a signature twice:
//! - [`UpdateKey::check_release`] when `latest.json` is read, before anything
//!   is offered: the signature must parse, be made by this key, use the
//!   pre-hashed algorithm `tauri signer` writes, and name the manifest's
//!   version in its trusted comment. A manifest that fails is ignored.
//! - [`UpdateKey::verify_installer`] after the download, before anything is
//!   stopped or run: the whole signature over the installer's bytes,
//!   including the global signature over the trusted comment, and the
//!   version it names. An installer that fails is never run.
//!
//! tauri-plugin-updater verifies the download as well, with the same key;
//! this check is ours, so it is tested on every platform.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use minisign_verify::{PublicKey, Signature};

/// The placeholder `tauri.conf.json` holds until the owner makes the key
/// (owner-setup item 5). With it, the updater checks nothing.
pub const PLACEHOLDER: &str = "REFAB_UPDATER_PUBKEY_PLACEHOLDER";

/// Why a signature was not accepted. The text is for the log and for one
/// line in Settings → Updates; it never holds key material.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignatureError {
    /// The key or the signature is not a minisign text in base64.
    Malformed(&'static str),
    /// Made with another key.
    OtherKey,
    /// Not the pre-hashed Ed25519 signature `tauri signer` makes.
    Algorithm,
    /// The trusted comment names another version (or none).
    Version {
        /// What the manifest says.
        announced: String,
        /// What the signature says, if anything.
        signed: Option<String>,
    },
    /// The bytes or the trusted comment do not verify.
    Invalid,
}

impl std::fmt::Display for SignatureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SignatureError::Malformed(what) => write!(f, "the {what} is not readable"),
            SignatureError::OtherKey => f.write_str("it was not signed with Refab's update key"),
            SignatureError::Algorithm => f.write_str("it was signed the wrong way"),
            SignatureError::Version { announced, signed } => match signed {
                Some(s) => write!(f, "it was signed for version {s}, not {announced}"),
                None => write!(f, "its signature names no version (expected {announced})"),
            },
            SignatureError::Invalid => f.write_str("its signature does not match the file"),
        }
    }
}

impl std::error::Error for SignatureError {}

fn tauri_text(b64: &str, what: &'static str) -> Result<String, SignatureError> {
    let bytes = STANDARD
        .decode(b64.trim())
        .map_err(|_| SignatureError::Malformed(what))?;
    String::from_utf8(bytes).map_err(|_| SignatureError::Malformed(what))
}

fn signature(sig_b64: &str) -> Result<Signature, SignatureError> {
    let text = tauri_text(sig_b64, "signature")?;
    Signature::decode(&text).map_err(|e| match e {
        minisign_verify::Error::UnsupportedAlgorithm => SignatureError::Algorithm,
        _ => SignatureError::Malformed("signature"),
    })
}

/// The `version:` field of a trusted comment (`timestamp:…<TAB>file:…<TAB>
/// version:X.Y.Z`), as `tauri signer sign --app-version` writes it.
pub fn signed_version(trusted_comment: &str) -> Option<&str> {
    trusted_comment
        .split('\t')
        .find_map(|field| field.strip_prefix("version:"))
        .map(str::trim)
}

fn same_version(announced: &str, signed: Option<&str>) -> Result<(), SignatureError> {
    let plain = |v: &str| v.trim().trim_start_matches('v').to_owned();
    match signed {
        Some(s) if plain(s) == plain(announced) => Ok(()),
        _ => Err(SignatureError::Version {
            announced: announced.to_owned(),
            signed: signed.map(str::to_owned),
        }),
    }
}

/// The updater public key built into this app.
#[derive(Clone, Debug)]
pub struct UpdateKey {
    key: PublicKey,
}

impl UpdateKey {
    /// From the Tauri form (base64 of the minisign public key file).
    /// `None` for the placeholder.
    pub fn from_tauri(pubkey_b64: &str) -> Result<Option<UpdateKey>, SignatureError> {
        if pubkey_b64.trim() == PLACEHOLDER || pubkey_b64.trim().is_empty() {
            return Ok(None);
        }
        let text = tauri_text(pubkey_b64, "public key")?;
        let key = PublicKey::decode(&text).map_err(|_| SignatureError::Malformed("public key"))?;
        Ok(Some(UpdateKey { key }))
    }

    /// The key in `tauri.conf.json` (`plugins.updater.pubkey`), read from
    /// the file this app was built with. `None` while it is the
    /// placeholder or missing.
    pub fn built_in() -> Option<UpdateKey> {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../../tauri.conf.json")).ok()?;
        let pubkey = conf["plugins"]["updater"]["pubkey"].as_str()?;
        match UpdateKey::from_tauri(pubkey) {
            Ok(key) => key,
            Err(e) => {
                tracing::error!(error = %e, "the built-in update key is not readable; updates are off");
                None
            }
        }
    }

    /// When `latest.json` is read: is this signature, for this version,
    /// one this key made? (The bytes are checked after the download.)
    pub fn check_release(&self, signature_b64: &str, version: &str) -> Result<(), SignatureError> {
        let sig = signature(signature_b64)?;
        // Checks the key ID and that the signature is pre-hashed, without
        // the file.
        self.key.verify_stream(&sig).map_err(|e| match e {
            minisign_verify::Error::UnexpectedKeyId => SignatureError::OtherKey,
            minisign_verify::Error::UnsupportedLegacyMode => SignatureError::Algorithm,
            _ => SignatureError::Invalid,
        })?;
        same_version(version, signed_version(sig.trusted_comment()))
    }

    /// After the download: do these bytes verify, for this version?
    pub fn verify_installer(
        &self,
        bytes: &[u8],
        signature_b64: &str,
        version: &str,
    ) -> Result<(), SignatureError> {
        let sig = signature(signature_b64)?;
        // Pre-hashed only (no legacy signatures): what `tauri signer` makes.
        self.key.verify(bytes, &sig, false).map_err(|e| match e {
            minisign_verify::Error::UnexpectedKeyId => SignatureError::OtherKey,
            minisign_verify::Error::UnexpectedAlgorithm => SignatureError::Algorithm,
            _ => SignatureError::Invalid,
        })?;
        // The trusted comment is covered by the global signature checked
        // above, so its version can be believed only now.
        same_version(version, signed_version(sig.trusted_comment()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_placeholder_is_no_key() {
        assert!(UpdateKey::from_tauri(PLACEHOLDER).unwrap().is_none());
        assert!(UpdateKey::from_tauri("not base64 !").is_err());
    }

    #[test]
    fn the_signed_version_is_read_from_the_trusted_comment() {
        assert_eq!(
            signed_version("timestamp:1\tfile:Refab_0.1.0_x64-setup.exe\tversion:0.1.0"),
            Some("0.1.0")
        );
        assert_eq!(signed_version("timestamp:1\tfile:x"), None);
        assert!(same_version("0.1.0", Some("v0.1.0")).is_ok());
        assert!(same_version("0.2.0", Some("0.1.0")).is_err());
        assert!(same_version("0.2.0", None).is_err());
    }
}
