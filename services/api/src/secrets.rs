//! Server-side secrets behind one trait (CLAUDE.md rule 5).
//!
//! [`SecretStore`] holds the server's own secrets (the approval-token signing
//! key, used by M1-10) and decides what happens to a printer access code once
//! it has been relayed to the bridge. [`EnvSecretStore`] is the cloud
//! implementation: secrets come from the environment (Fly secrets in
//! production), and an access code is kept nowhere. A store on another
//! platform (for example Windows DPAPI) implements the same trait.

use async_trait::async_trait;
use refab_protocol::{AccountId, PrinterId, Secret};

/// A named server secret.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SecretName {
    /// The Ed25519 key that signs approval tokens (ADR-0015).
    ApprovalTokenSigningKey,
}

impl SecretName {
    /// The environment variable that holds it (`.env.example`).
    pub fn env_var(self) -> &'static str {
        match self {
            SecretName::ApprovalTokenSigningKey => "APPROVAL_TOKEN_SIGNING_KEY",
        }
    }
}

/// What became of a relayed access code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Custody {
    /// Dropped (and zeroed): only the bridge has it.
    Discarded,
    /// Kept by this store, encrypted at rest.
    Kept,
}

/// The secret store failed (the message never holds a secret).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecretError(pub String);

impl std::fmt::Display for SecretError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "secret store: {}", self.0)
    }
}

impl std::error::Error for SecretError {}

/// Where server-side secrets live.
#[async_trait]
pub trait SecretStore: Send + Sync + 'static {
    /// A server secret, if configured.
    async fn get(&self, name: SecretName) -> Result<Option<Secret>, SecretError>;

    /// Called once with a printer's access code after `printer.add` carried
    /// it to the bridge. The code is never written to the database or a log
    /// whatever the store does with it.
    async fn keep_access_code(
        &self,
        account: &AccountId,
        printer: &PrinterId,
        code: Secret,
    ) -> Result<Custody, SecretError>;
}

/// Secrets from environment variables; access codes are never kept.
#[derive(Clone, Copy, Debug, Default)]
pub struct EnvSecretStore;

#[async_trait]
impl SecretStore for EnvSecretStore {
    async fn get(&self, name: SecretName) -> Result<Option<Secret>, SecretError> {
        Ok(std::env::var(name.env_var())
            .ok()
            .filter(|v| !v.is_empty())
            .map(Secret::new))
    }

    async fn keep_access_code(
        &self,
        _account: &AccountId,
        _printer: &PrinterId,
        code: Secret,
    ) -> Result<Custody, SecretError> {
        drop(code);
        Ok(Custody::Discarded)
    }
}
