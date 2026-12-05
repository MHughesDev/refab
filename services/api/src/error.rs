//! Errors of the application services. The HTTP layer maps them to status
//! codes (`http::error`). Messages never carry a secret.

use refab_config::Refusal;
use serde_json::{Value, json};

/// Why a service call did not succeed.
#[derive(Debug)]
pub enum ServiceError {
    /// The database failed.
    Sql(sqlx::Error),
    /// No such object.
    NotFound(&'static str),
    /// A settings or grant rule refused the change; nothing changed.
    Refused(Refusal),
    /// The caller may not do this (`code` says why, e.g. `human_only`).
    Forbidden {
        /// Machine-readable code.
        code: &'static str,
        /// For people.
        message: String,
    },
    /// The request conflicts with the current state (e.g. `version_conflict`).
    Conflict {
        /// Machine-readable code.
        code: &'static str,
        /// For people.
        message: String,
    },
    /// The request is malformed.
    BadRequest(String),
    /// A dependency (the files folder, the bridge link) is unavailable.
    Unavailable(String),
    /// A bug or an unexpected state.
    Internal(String),
    /// A refusal with its own code and structured, non-secret detail for
    /// the caller (e.g. `no_printer_available` with each printer and why it
    /// was not eligible; `routing_needs_a_model`).
    Detailed {
        /// How the HTTP layer answers it.
        status: DetailStatus,
        /// Machine-readable code.
        code: &'static str,
        /// For people.
        message: String,
        /// Extra structured detail, if any.
        detail: Option<Value>,
    },
}

/// The HTTP class of a [`ServiceError::Detailed`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DetailStatus {
    /// `400`.
    BadRequest,
    /// `403`.
    Forbidden,
    /// `409`.
    Conflict,
}

impl ServiceError {
    /// An internal error from anything displayable.
    pub fn internal(e: impl std::fmt::Display) -> Self {
        ServiceError::Internal(e.to_string())
    }

    /// The machine-readable code.
    pub fn code(&self) -> &'static str {
        match self {
            ServiceError::Sql(_) | ServiceError::Internal(_) => "internal",
            ServiceError::NotFound(_) => "not_found",
            ServiceError::Refused(r) => r.code(),
            ServiceError::Forbidden { code, .. }
            | ServiceError::Conflict { code, .. }
            | ServiceError::Detailed { code, .. } => code,
            ServiceError::BadRequest(_) => "bad_request",
            ServiceError::Unavailable(_) => "unavailable",
        }
    }

    /// Non-secret facts for the activity log.
    pub fn detail(&self) -> Value {
        match self {
            ServiceError::Refused(r) => json!({"code": r.code(), "key": r.key}),
            other => json!({"code": other.code()}),
        }
    }
}

impl std::fmt::Display for ServiceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ServiceError::Sql(e) => write!(f, "database error: {e}"),
            ServiceError::NotFound(what) => write!(f, "{what} not found"),
            ServiceError::Refused(r) => write!(f, "{r}"),
            ServiceError::Forbidden { message, .. }
            | ServiceError::Conflict { message, .. }
            | ServiceError::Detailed { message, .. }
            | ServiceError::BadRequest(message)
            | ServiceError::Unavailable(message)
            | ServiceError::Internal(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for ServiceError {}

impl From<sqlx::Error> for ServiceError {
    fn from(e: sqlx::Error) -> Self {
        ServiceError::Sql(e)
    }
}
