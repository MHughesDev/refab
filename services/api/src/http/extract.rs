//! Authentication extractors.
//!
//! [`Principal`]: a person's session or an agent token, verified and mapped
//! to its account (a person's first sign-in creates the account). An agent
//! token must name the OAuth client of a grant on that account.
//!
//! [`HumanUser`]: only a person's own session. An agent credential (an MCP
//! client's token or the Refab Assistant's) gets `403 human_only`, and the
//! attempt is written to the activity log.

use axum::extract::{FromRequestParts, MatchedPath};
use axum::http::StatusCode;
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use serde_json::json;

use crate::accounts;
use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::auth::{AuthError, Credential};
use crate::auth::{HumanUser, Principal};
use crate::http::error::ApiError;
use crate::state::AppState;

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
    let token = bearer(parts)?;
    match state.verifier.verify(token).await? {
        Credential::HumanSession {
            issuer,
            subject,
            email,
        } => {
            let s = accounts::sign_in(&state.db, &issuer, &subject, email.as_deref()).await?;
            Ok(Principal::Human(HumanUser::new(s.account, s.user)))
        }
        Credential::AgentToken {
            issuer,
            subject,
            client_id,
        } => {
            let (account, _user) = accounts::identify(&state.db, &issuer, &subject)
                .await?
                .ok_or_else(|| {
                    ApiError::new(
                        StatusCode::UNAUTHORIZED,
                        "no_account",
                        "the user who authorised this agent has no Refab account",
                    )
                })?;
            let mut tx = state
                .db
                .tenant(&account)
                .await
                .map_err(crate::error::ServiceError::from)?;
            let grant = accounts::grant_for_client(&mut tx, &client_id).await?;
            tx.commit()
                .await
                .map_err(crate::error::ServiceError::from)?;
            let grant = grant.ok_or_else(|| {
                ApiError::new(
                    StatusCode::FORBIDDEN,
                    "no_agent_grant",
                    "this agent has no grant on the account",
                )
            })?;
            if grant.grant.revoked {
                return Err(ApiError::new(
                    StatusCode::FORBIDDEN,
                    "grant_revoked",
                    "the user revoked this agent's grant",
                ));
            }
            Ok(Principal::Agent(accounts::agent_principal(
                &account, &grant,
            )))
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

impl FromRequestParts<AppState> for HumanUser {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        match authenticate(parts, state).await? {
            Principal::Human(h) => Ok(h),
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
                if let Err(e) = activity::record_alone(&state.db, agent.account_id(), entry).await {
                    tracing::error!(error = %e, "could not log a refused human-only request");
                }
                Err(ApiError::human_only())
            }
        }
    }
}
