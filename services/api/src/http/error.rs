//! Errors as HTTP responses: `{"error": {"code", "message", …}}`.
//! Messages never carry a secret, and 4xx bodies are not logged.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};

use crate::error::{DetailStatus, ServiceError};
use crate::principal::AuthError;

/// An error response.
#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: String,
    extra: Map<String, Value>,
}

impl ApiError {
    /// A response with a status, code and message.
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        ApiError {
            status,
            code,
            message: message.into(),
            extra: Map::new(),
        }
    }

    /// Add a field to the error object.
    pub fn with(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.extra.insert(key.to_owned(), value.into());
        self
    }

    /// The status.
    pub fn status(&self) -> StatusCode {
        self.status
    }

    /// The code.
    pub fn code(&self) -> &'static str {
        self.code
    }

    /// The answer an agent credential gets on a human-only endpoint.
    pub fn human_only() -> Self {
        ApiError::new(
            StatusCode::FORBIDDEN,
            "human_only",
            "only a person can do this, in the Refab app on a paired phone or in the tray on the PC; agents cannot",
        )
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut body = Map::new();
        body.insert("code".into(), json!(self.code));
        body.insert("message".into(), json!(self.message));
        body.extend(self.extra);
        let mut res = (self.status, Json(json!({ "error": body }))).into_response();
        if self.status == StatusCode::UNAUTHORIZED {
            res.headers_mut().insert(
                header::WWW_AUTHENTICATE,
                HeaderValue::from_static("Bearer error=\"invalid_token\""),
            );
        }
        res
    }
}

impl From<AuthError> for ApiError {
    fn from(e: AuthError) -> Self {
        let (status, code) = match e {
            AuthError::Missing => (StatusCode::UNAUTHORIZED, "unauthenticated"),
            AuthError::Expired => (StatusCode::UNAUTHORIZED, "credential_expired"),
            AuthError::Invalid(_) => (StatusCode::UNAUTHORIZED, "invalid_credential"),
            AuthError::Unavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                "credential_check_unavailable",
            ),
        };
        ApiError::new(status, code, e.to_string())
    }
}

impl From<ServiceError> for ApiError {
    fn from(e: ServiceError) -> Self {
        let status = match &e {
            ServiceError::Sql(_) | ServiceError::Internal(_) => {
                tracing::error!(error = %e, "internal error");
                return ApiError::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal",
                    "internal error",
                );
            }
            ServiceError::NotFound(_) => StatusCode::NOT_FOUND,
            ServiceError::Refused(r) if r.code() == "settings_change_refused" => {
                StatusCode::FORBIDDEN
            }
            ServiceError::Refused(_) => StatusCode::UNPROCESSABLE_ENTITY,
            ServiceError::Forbidden { .. } => StatusCode::FORBIDDEN,
            ServiceError::Conflict { .. } => StatusCode::CONFLICT,
            ServiceError::BadRequest(_) => StatusCode::BAD_REQUEST,
            ServiceError::Unavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
            ServiceError::Detailed { status, .. } => match status {
                DetailStatus::BadRequest => StatusCode::BAD_REQUEST,
                DetailStatus::Forbidden => StatusCode::FORBIDDEN,
                DetailStatus::Conflict => StatusCode::CONFLICT,
            },
        };
        let mut err = ApiError::new(status, e.code(), e.to_string());
        if let ServiceError::Refused(r) = &e {
            err = err.with("key", r.key.clone());
        }
        if let ServiceError::Detailed {
            detail: Some(d), ..
        } = &e
        {
            err = err.with("detail", d.clone());
        }
        err
    }
}

impl From<JsonRejection> for ApiError {
    fn from(e: JsonRejection) -> Self {
        ApiError::new(StatusCode::BAD_REQUEST, "bad_request", e.body_text())
    }
}
