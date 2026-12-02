//! Runtime configuration from the environment. The names in `.env.example`
//! are the contract (`DATABASE_URL`, `DATABASE_URL_DIRECT`, `OBJECT_STORE_*`,
//! `AWS_*`, `OIDC_ISSUER_URL`, `OIDC_AUDIENCE`, `RUST_LOG`); the `REFAB_*`
//! names below are optional and have development defaults.

use std::env;

/// Which object store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ObjectStoreConfig {
    /// The local filesystem (development).
    Local {
        /// `OBJECT_STORE_LOCAL_DIR`.
        dir: String,
    },
    /// S3 / R2 from the `AWS_*` variables.
    S3,
}

/// Everything `serve` needs. `Debug` never prints the database URL.
#[derive(Clone)]
pub struct AppConfig {
    /// `DATABASE_URL`: the API's non-owner role.
    pub database_url: String,
    /// `OIDC_ISSUER_URL`.
    pub oidc_issuer: String,
    /// `OIDC_AUDIENCE`.
    pub oidc_audience: String,
    /// `OBJECT_STORE_BACKEND` and friends.
    pub object_store: ObjectStoreConfig,
    /// `REFAB_LISTEN_ADDR` (default `127.0.0.1:8080`).
    pub listen_addr: String,
    /// `REFAB_PUBLIC_URL`: how clients reach this API (default
    /// `http://127.0.0.1:8080`); used for local presigned URLs.
    pub public_url: String,
    /// `REFAB_WEB_URL` (default `https://refab.ai`): settings links.
    pub web_url: String,
}

impl std::fmt::Debug for AppConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppConfig")
            .field("database_url", &"<redacted>")
            .field("oidc_issuer", &self.oidc_issuer)
            .field("oidc_audience", &self.oidc_audience)
            .field("object_store", &self.object_store)
            .field("listen_addr", &self.listen_addr)
            .field("public_url", &self.public_url)
            .field("web_url", &self.web_url)
            .finish()
    }
}

fn required(name: &str) -> Result<String, String> {
    match env::var(name) {
        Ok(v) if !v.trim().is_empty() => Ok(v),
        _ => Err(format!("{name} is not set")),
    }
}

fn optional(name: &str, default: &str) -> String {
    env::var(name)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| default.to_owned())
}

impl AppConfig {
    /// Read the configuration from the environment.
    pub fn from_env() -> Result<Self, String> {
        let object_store = match optional("OBJECT_STORE_BACKEND", "local").as_str() {
            "local" => ObjectStoreConfig::Local {
                dir: optional("OBJECT_STORE_LOCAL_DIR", "target/dev-objects"),
            },
            "s3" => ObjectStoreConfig::S3,
            other => {
                return Err(format!(
                    "OBJECT_STORE_BACKEND must be local or s3, not {other}"
                ));
            }
        };
        Ok(AppConfig {
            database_url: required("DATABASE_URL")?,
            oidc_issuer: required("OIDC_ISSUER_URL")?,
            oidc_audience: required("OIDC_AUDIENCE")?,
            object_store,
            listen_addr: optional("REFAB_LISTEN_ADDR", "127.0.0.1:8080"),
            public_url: optional("REFAB_PUBLIC_URL", "http://127.0.0.1:8080"),
            web_url: optional("REFAB_WEB_URL", "https://refab.ai"),
        })
    }
}
