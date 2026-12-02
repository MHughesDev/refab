//! The hub's endpoints (spec "Requests"): `POST /devices/pair`,
//! `POST /devices/challenge`, `POST /devices/session` and the `GET /hub`
//! WebSocket upgrade.
//!
//! Served only to a loopback peer (CLAUDE.md rule 4, ADR-0028): every
//! request is checked here, whatever listener it came in on, so the hub is
//! safe even if a listener were wrong. A request from any other peer, with
//! no known peer, or carrying an `Origin` header (a web page in a browser on
//! the PC) gets `404`. Refusals are `{error, message?}` as the bridge reads
//! them. Bodies, headers and URLs are never logged.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Instant;

use axum::body::Bytes;
use axum::extract::{MatchedPath, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use hyper_util::rt::TokioIo;
use refab_protocol::pairing::{
    AuthErrorBody, AuthErrorCode, CHALLENGE_PATH, ChallengeRequest, HUB_PATH, PAIR_PATH,
    PairRequest, SESSION_PATH, SessionRequest,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};
use zeroize::Zeroizing;

use super::Hub;
use super::auth::Refusal;
use crate::http::extract::peer;

/// Largest frame or message a bridge may send.
pub const MAX_MESSAGE_BYTES: usize = 1 << 20;

/// The hub's routes, to merge into the server's router.
pub fn routes(hub: Arc<Hub>) -> Router {
    Router::new()
        .route(PAIR_PATH, post(pair))
        .route(CHALLENGE_PATH, post(challenge))
        .route(SESSION_PATH, post(session))
        .route(HUB_PATH, get(upgrade))
        .layer(middleware::from_fn(loopback_only))
        .with_state(hub)
}

/// Is this peer on this PC? IPv4-mapped loopback counts.
pub fn is_loopback_peer(peer: Option<SocketAddr>) -> bool {
    peer.is_some_and(|p| match p.ip() {
        IpAddr::V4(v4) => v4.is_loopback(),
        IpAddr::V6(v6) => {
            v6.is_loopback() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        }
    })
}

/// Loopback peers only, never a browser; one log line per request (route
/// template and status only).
async fn loopback_only(req: Request, next: Next) -> Response {
    let route = req
        .extensions()
        .get::<MatchedPath>()
        .map_or_else(|| "unmatched".to_owned(), |p| p.as_str().to_owned());
    if !is_loopback_peer(peer(req.extensions())) || req.headers().contains_key(header::ORIGIN) {
        tracing::warn!(target: "refab_api::hub", route = %route, "hub request from a peer that is not loopback, or from a browser; refused");
        return StatusCode::NOT_FOUND.into_response();
    }
    let started = Instant::now();
    let method = req.method().clone();
    let res = next.run(req).await;
    tracing::info!(
        target: "refab_api::hub",
        %method,
        route = %route,
        status = res.status().as_u16(),
        ms = started.elapsed().as_millis() as u64,
        "request"
    );
    res
}

fn refusal(code: AuthErrorCode) -> Response {
    let status = match code {
        AuthErrorCode::Malformed => StatusCode::BAD_REQUEST,
        AuthErrorCode::InvalidCode | AuthErrorCode::Revoked => StatusCode::FORBIDDEN,
        AuthErrorCode::RateLimited => StatusCode::TOO_MANY_REQUESTS,
        AuthErrorCode::ChallengeInvalid | AuthErrorCode::BadSignature => StatusCode::UNAUTHORIZED,
    };
    (
        status,
        Json(AuthErrorBody {
            error: code,
            message: None,
        }),
    )
        .into_response()
}

fn answer<T: Serialize>(result: Result<T, Refusal>) -> Response {
    match result {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(Refusal::Code(code)) => refusal(code),
        Err(Refusal::Internal(e)) => {
            tracing::error!(target: "refab_api::hub", error = %e, "hub request failed");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

fn parse<T: DeserializeOwned>(body: &Bytes) -> Result<T, Response> {
    // The parse error is never shown or logged: the body may hold a code.
    serde_json::from_slice(body).map_err(|_| refusal(AuthErrorCode::Malformed))
}

async fn pair(State(hub): State<Arc<Hub>>, body: Bytes) -> Response {
    match parse::<PairRequest>(&body) {
        Ok(req) => answer(hub.pair(req).await),
        Err(res) => res,
    }
}

async fn challenge(State(hub): State<Arc<Hub>>, body: Bytes) -> Response {
    match parse::<ChallengeRequest>(&body) {
        Ok(req) => answer(hub.challenge(req).await),
        Err(res) => res,
    }
}

async fn session(State(hub): State<Arc<Hub>>, body: Bytes) -> Response {
    match parse::<SessionRequest>(&body) {
        Ok(req) => answer(hub.session_token(req).await),
        Err(res) => res,
    }
}

fn unauthorized() -> Response {
    let mut res = StatusCode::UNAUTHORIZED.into_response();
    res.headers_mut().insert(
        header::WWW_AUTHENTICATE,
        HeaderValue::from_static("Bearer error=\"invalid_token\""),
    );
    res
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    let token = token.trim();
    (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty()).then_some(token)
}

fn header_has(headers: &HeaderMap, name: header::HeaderName, word: &str) -> bool {
    headers
        .get_all(name)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|w| w.trim().eq_ignore_ascii_case(word))
}

/// `GET /hub`: a WebSocket upgrade with a single-use session token.
async fn upgrade(State(hub): State<Arc<Hub>>, mut req: Request) -> Response {
    let Some(token) = bearer(req.headers()).map(|t| Zeroizing::new(t.to_owned())) else {
        return unauthorized();
    };
    let headers = req.headers();
    let key = headers
        .get(header::SEC_WEBSOCKET_KEY)
        .map(|k| k.as_bytes().to_vec());
    let is_upgrade = header_has(headers, header::CONNECTION, "upgrade")
        && header_has(headers, header::UPGRADE, "websocket")
        && headers
            .get(header::SEC_WEBSOCKET_VERSION)
            .is_some_and(|v| v.as_bytes() == b"13");
    let (Some(key), true) = (key, is_upgrade) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    // The token is used up only for a request that can be upgraded.
    let Some(on_upgrade) = req.extensions_mut().remove::<hyper::upgrade::OnUpgrade>() else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let Some(grant) = hub.accept_session_token(&token).await else {
        return unauthorized();
    };
    let device = grant.device_id.clone();
    tokio::spawn(async move {
        match on_upgrade.await {
            Ok(upgraded) => {
                let config = WebSocketConfig::default()
                    .max_message_size(Some(MAX_MESSAGE_BYTES))
                    .max_frame_size(Some(MAX_MESSAGE_BYTES));
                let ws = WebSocketStream::from_raw_socket(
                    TokioIo::new(upgraded),
                    Role::Server,
                    Some(config),
                )
                .await;
                hub.run_session(grant, ws).await;
            }
            Err(e) => {
                tracing::warn!(target: "refab_api::hub", device_id = %device, error = %e, "the hub upgrade failed")
            }
        }
    });
    let mut res = StatusCode::SWITCHING_PROTOCOLS.into_response();
    let h = res.headers_mut();
    h.insert(header::CONNECTION, HeaderValue::from_static("upgrade"));
    h.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
    h.insert(
        header::SEC_WEBSOCKET_ACCEPT,
        HeaderValue::from_str(&derive_accept_key(&key)).expect("base64 is a valid header"),
    );
    res
}
