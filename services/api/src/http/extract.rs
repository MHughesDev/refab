//! Authentication extractors: the human-only boundary (ADR-0022, ADR-0028).
//!
//! [`Principal`]: a person (the tray or a paired phone) or an agent under its
//! grant. The credential is checked by the installed
//! [`CredentialVerifier`](crate::principal::CredentialVerifier); an agent's
//! grant is loaded on every request, so revoking it takes effect at once.
//! A request without a credential gets `401` on every route.
//!
//! [`Person`]: only a person. An agent credential (the Refab Assistant's or
//! an outside agent's) gets `403 human_only`, and the attempt is written to
//! the activity log.

use std::net::SocketAddr;

use axum::extract::connect_info::{ConnectInfo, MockConnectInfo};
use axum::extract::{FromRequestParts, MatchedPath};
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use axum::http::{Extensions, StatusCode};
use serde_json::json;

use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::error::ServiceError;
use crate::grants;
use crate::http::error::ApiError;
use crate::principal::{AuthError, Identity, Person, PersonVia, Presented, Principal};
use crate::state::AppState;

/// The peer address, when the listener recorded it.
pub fn peer(extensions: &Extensions) -> Option<SocketAddr> {
    extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0)
        .or_else(|| extensions.get::<MockConnectInfo<SocketAddr>>().map(|c| c.0))
}

fn bearer(parts: &Parts) -> Result<&str, AuthError> {
    let value = parts
        .headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .ok_or(AuthError::Missing)?;
    let (scheme, token) = value.split_once(' ').ok_or(AuthError::Missing)?;
    if !scheme.eq_ignore_ascii_case("bearer") || token.trim().is_empty() {
        return Err(AuthError::Missing);
    }
    Ok(token.trim())
}

async fn authenticate(parts: &Parts, state: &AppState) -> Result<Principal, ApiError> {
    let presented = Presented {
        bearer: bearer(parts)?,
        peer: peer(&parts.extensions),
    };
    let person = |via| Principal::Person(Person::new(via, state.install.person_id.clone()));
    match state.verifier.verify(presented).await? {
        Identity::Tray => Ok(person(PersonVia::Tray)),
        Identity::Phone { phone_id } => Ok(person(PersonVia::Phone(phone_id))),
        Identity::Agent { agent_id } => {
            let mut tx = state.db.read().await.map_err(ServiceError::from)?;
            let grant = grants::get(&mut tx, &agent_id).await?;
            tx.rollback().await.map_err(ServiceError::from)?;
            let grant = grant.ok_or_else(|| {
                ApiError::new(
                    StatusCode::FORBIDDEN,
                    "no_agent_grant",
                    "this agent has no grant",
                )
            })?;
            if grant.grant.revoked {
                return Err(ApiError::new(
                    StatusCode::FORBIDDEN,
                    "grant_revoked",
                    "the user revoked this agent's grant",
                ));
            }
            Ok(Principal::Agent(grant.principal()))
        }
    }
}

impl FromRequestParts<AppState> for Principal {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        authenticate(parts, state).await
    }
}

impl FromRequestParts<AppState> for Person {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        match authenticate(parts, state).await? {
            Principal::Person(p) => Ok(p),
            agent @ Principal::Agent(_) => {
                let route = parts
                    .extensions
                    .get::<MatchedPath>()
                    .map_or("?", MatchedPath::as_str)
                    .to_owned();
                let entry = Entry::new(
                    ActorRef::from(&agent),
                    "human_only.refused",
                    Outcome::Refused,
                )
                .subject(format!("{} {route}", parts.method))
                .detail(json!({"code": "human_only"}));
                if let Err(e) = activity::record_alone(&state.db, entry).await {
                    tracing::error!(error = %e, "could not log a refused human-only request");
                }
                Err(ApiError::human_only())
            }
        }
    }
}
