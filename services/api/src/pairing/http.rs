//! The pairing and phone routes (safety policy, "Pairing a phone").
//!
//! - `POST /v1/pairing/qr` `{remote?}` (tray only) → `{payload,
//!   expires_at}`. `remote` is the welcome screen's tick (W-09, ADR-0058):
//!   the claim of a phone with a link key then turns the remote link and
//!   that phone's remote access on, in one step (see `remote_at_pairing`).
//! - `POST /v1/pairing/claim` `{code, name, link_key?}` (local-network
//!   listener only, never over the remote link, no credential) → `201
//!   {phone_id, credential}`, plus `pc_link_key` and `link_secret` when the
//!   phone sent its link key (`remote-link.md`).
//! - `GET /v1/phones` (each row also says `link_key`, `remote`,
//!   `remote_lapsed` and `connected_remotely`), `PATCH /v1/phones/{phone_id}`
//!   `{name?, remote?}`, `DELETE /v1/phones/{phone_id}`,
//!   `POST /v1/phones/{phone_id}/disconnect-remote` (tray only).
//!
//! Tray only: a phone gets `403 tray_only`, an agent `403 human_only`.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{Extensions, StatusCode};
use axum::routing::{patch, post};
use axum::{Extension, Json, Router};
use refab_policy::HumanOnlyAction;
use refab_protocol::Secret;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{ClaimError, Pairing, QrError, phones};
use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::auth::{store_unavailable, tray_only};
use crate::error::ServiceError;
use crate::http::error::ApiError;
use crate::http::extract::peer;
use crate::listen::Side;
use crate::principal::Person;
use crate::state::AppState;

type ApiResult<T> = Result<T, ApiError>;
type JsonBody<T> = Result<Json<T>, axum::extract::rejection::JsonRejection>;

/// The routes, registered by `http::router`. The listeners add the
/// [`Pairing`] and [`Side`] extensions (`crate::listen`).
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/pairing/qr", post(qr))
        .route("/v1/pairing/claim", post(claim))
        .route("/v1/phones", axum::routing::get(list))
        .route("/v1/phones/{phone_id}", patch(rename).delete(remove))
        .route(
            "/v1/phones/{phone_id}/disconnect-remote",
            post(disconnect_remote),
        )
}

fn pairing(ext: Option<Extension<Arc<Pairing>>>) -> ApiResult<Arc<Pairing>> {
    ext.map(|Extension(p)| p).ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "unavailable",
            "phone pairing is not available",
        )
    })
}

async fn log(app: &AppState, entry: Entry) -> ApiResult<()> {
    activity::record_alone(&app.db, entry)
        .await
        .map_err(|e| ServiceError::from(e).into())
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct QrRequest {
    /// The welcome screen's tick "Also let this phone reach Refab away from
    /// home".
    #[serde(default)]
    remote: bool,
}

async fn qr(
    State(app): State<AppState>,
    person: Person,
    ext: Option<Extension<Arc<Pairing>>>,
    body: axum::body::Bytes,
) -> ApiResult<Json<Value>> {
    tray_only(
        &app,
        &person,
        HumanOnlyAction::PairPhone,
        "POST /v1/pairing/qr",
    )
    .await?;
    let req: QrRequest = if body.iter().all(u8::is_ascii_whitespace) {
        QrRequest::default()
    } else {
        serde_json::from_slice(&body).map_err(|_| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "bad_request",
                "send {} or {\"remote\": true|false}",
            )
        })?
    };
    let pairing = pairing(ext)?;
    let qr = pairing.qr_with(req.remote).map_err(|QrError::LanOff| {
        ApiError::new(
            StatusCode::CONFLICT,
            "lan_off",
            "the server is not listening on the local network; turn phone access on in the tray",
        )
    })?;
    log(
        &app,
        Entry::new(
            ActorRef::from(&person),
            "phone.pairing_started",
            Outcome::Ok,
        )
        .detail(json!({"expires_at": qr.expires_at, "remote": req.remote})),
    )
    .await?;
    Ok(Json(json!({
        "payload": qr.payload.expose(),
        "expires_at": qr.expires_at,
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClaimRequest {
    code: Secret,
    /// The phone's device model (W-11: no name field); `Phone` when left
    /// out. The server makes it unique among the paired phones.
    #[serde(default = "default_phone_name")]
    name: String,
    /// The phone's Ed25519 link key, 64 lower-case hex.
    #[serde(default)]
    link_key: Option<String>,
}

fn default_phone_name() -> String {
    "Phone".to_owned()
}

fn not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "not_found", "not found")
}

async fn claim(
    State(app): State<AppState>,
    side: Option<Extension<Side>>,
    ext: Option<Extension<Arc<Pairing>>>,
    extensions: Extensions,
    body: JsonBody<ClaimRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    // Only phones pair, only on the local-network listener, and never over
    // the remote link (its own middleware answers 404 first; this is the
    // second check).
    if !matches!(side, Some(Extension(Side::Lan)))
        || extensions.get::<crate::remote::Remote>().is_some()
    {
        return Err(not_found());
    }
    let pairing = pairing(ext)?;
    let Json(req) = body?;
    let link_key = match req.link_key.as_deref() {
        None => None,
        Some(k) => Some(crate::auth::from_hex::<32>(k).ok_or_else(|| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "bad_request",
                "link_key must be 64 lower-case hex characters",
            )
        })?),
    };
    let peer = peer(&extensions);
    match pairing
        .claim_with_link(peer, &req.code, &req.name, link_key)
        .await
    {
        Ok(super::Claimed {
            phone,
            credential,
            link,
            remote,
        }) => {
            // The phone is paired: a failure to log must not lose its
            // credential.
            let entry = Entry::new(
                ActorRef {
                    kind: "person",
                    id: Some(format!("phone:{}", phone.phone_id)),
                },
                "phone.paired",
                Outcome::Ok,
            )
            .subject(phone.phone_id.clone());
            if let Err(e) = activity::record_alone(&app.db, entry).await {
                tracing::error!(error = %e, "could not log a paired phone");
            }
            tracing::info!(phone_id = %phone.phone_id, "phone paired");
            let mut res = json!({
                "phone_id": phone.phone_id,
                "credential": credential.expose(),
            });
            if let Some((pc_key, secret)) = link {
                res["pc_link_key"] = json!(crate::auth::hex(&pc_key));
                res["link_secret"] = json!(secret.to_hex());
            }
            let remote = remote && remote_at_pairing(&app, &pairing, &phone.phone_id).await;
            res["remote"] = json!(remote);
            Ok((StatusCode::CREATED, Json(res)))
        }
        Err(ClaimError::RateLimited) => {
            tracing::warn!(peer = ?peer.map(|p| p.ip()), "pairing attempts rate-limited");
            Err(ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                "too many pairing attempts; wait a minute",
            ))
        }
        Err(ClaimError::InvalidCode) => {
            tracing::info!(peer = ?peer.map(|p| p.ip()), "pairing code refused");
            Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "invalid_code",
                "the pairing code is not valid; show a new QR code in the tray",
            ))
        }
        Err(ClaimError::BadName) => Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "the phone's name must be 1 to 64 characters",
        )),
        Err(ClaimError::Unavailable(e)) => Err(store_unavailable(e)),
    }
}

/// The welcome screen's tick, at the claim (W-09, ADR-0058; `remote-link.md`,
/// "The Windows app"): this phone's remote access on, then the remote link
/// on, in one step, each logged with the tray (the person who ticked it) as
/// the actor. While the kill switch is engaged the link stays off. Answers
/// whether the phone's remote access is on; a failure is logged and leaves
/// the phone paired.
async fn remote_at_pairing(app: &AppState, pairing: &Arc<Pairing>, phone_id: &str) -> bool {
    let Some(link) = pairing.remote().cloned() else {
        return false;
    };
    let tray = ActorRef {
        kind: "person",
        id: Some(crate::principal::PersonVia::Tray.actor_id()),
    };
    match pairing.phones().set_remote(phone_id, true).await {
        Ok(Some(info)) if info.link_key => {}
        Ok(_) => return false,
        Err(e) => {
            tracing::error!(error = %e, "could not give the paired phone remote access");
            return false;
        }
    }
    let entry = Entry::new(tray.clone(), "phone.remote_on", Outcome::Ok)
        .subject(phone_id.to_owned())
        .detail(json!({"via": "pairing"}));
    if let Err(e) = activity::record_alone(&app.db, entry).await {
        tracing::error!(error = %e, "could not log remote access given at pairing");
    }
    link_on(app, &link, tray, "pairing").await;
    true
}

/// A phone's remote access was turned on (at pairing, or its row's `Away
/// from home`, W-11): turn the remote link on too, unless the kill switch
/// is engaged, logged `remote_link.enabled` with `{"via": via}` when it was
/// off. Never turns the link off.
async fn link_on(
    app: &AppState,
    link: &Arc<crate::remote::RemoteLink>,
    actor: ActorRef,
    via: &str,
) {
    let stopped = match app.db.read().await {
        Ok(mut tx) => {
            let on = crate::kill_switch::engaged(&mut tx).await.unwrap_or(true);
            let _ = tx.rollback().await;
            on
        }
        Err(_) => true,
    };
    let was_on = crate::remote::load_settings(&app.db)
        .await
        .map(|s| s.enabled)
        .unwrap_or(false);
    if stopped {
        tracing::info!(via, "the kill switch is on: the remote link stays off");
    } else if !was_on {
        match link.set_enabled(true).await {
            Ok(()) => {
                let entry = Entry::new(actor, "remote_link.enabled", Outcome::Ok)
                    .detail(json!({"via": via}));
                if let Err(e) = activity::record_alone(&app.db, entry).await {
                    tracing::error!(error = %e, "could not log the remote link turned on");
                }
            }
            Err(e) => tracing::error!(error = %e, "could not turn the remote link on"),
        }
    }
    link.refresh().await;
}

async fn list(
    State(app): State<AppState>,
    person: Person,
    ext: Option<Extension<Arc<Pairing>>>,
) -> ApiResult<Json<Value>> {
    tray_only(&app, &person, HumanOnlyAction::PairPhone, "GET /v1/phones").await?;
    let pairing = pairing(ext)?;
    let phones = pairing.phones().list().await.map_err(store_unavailable)?;
    let link = pairing.remote();
    let rows: Vec<Value> = phones
        .into_iter()
        .map(|p| {
            let connected = link.is_some_and(|l| l.connected(&p.phone_id));
            let mut row = json!(p);
            row["connected_remotely"] = json!(connected);
            row
        })
        .collect();
    Ok(Json(json!({ "phones": rows })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RenameRequest {
    #[serde(default)]
    name: Option<String>,
    /// Turn the phone's remote access on or off (`remote-link.md`).
    #[serde(default)]
    remote: Option<bool>,
}

async fn rename(
    State(app): State<AppState>,
    person: Person,
    ext: Option<Extension<Arc<Pairing>>>,
    Path(phone_id): Path<String>,
    body: JsonBody<RenameRequest>,
) -> ApiResult<Json<Value>> {
    tray_only(
        &app,
        &person,
        HumanOnlyAction::PairPhone,
        "PATCH /v1/phones/{phone_id}",
    )
    .await?;
    let pairing = pairing(ext)?;
    let Json(req) = body?;
    if req.name.is_none() && req.remote.is_none() {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "send the phone's name, its remote access, or both",
        ));
    }
    if req.remote.is_some() {
        tray_only(
            &app,
            &person,
            HumanOnlyAction::RemoteLink,
            "PATCH /v1/phones/{phone_id}",
        )
        .await?;
    }
    let name = req
        .name
        .as_deref()
        .map(|n| {
            phones::clean_name(n).ok_or_else(|| {
                ApiError::new(
                    StatusCode::BAD_REQUEST,
                    "bad_request",
                    "the phone's name must be 1 to 64 characters",
                )
            })
        })
        .transpose()?;
    let mut phone = None;
    if let Some(name) = name {
        phone = Some(
            pairing
                .phones()
                .rename(&phone_id, &name)
                .await
                .map_err(store_unavailable)?
                .ok_or_else(|| ApiError::from(ServiceError::NotFound("phone")))?,
        );
        log(
            &app,
            Entry::new(ActorRef::from(&person), "phone.renamed", Outcome::Ok)
                .subject(phone_id.clone()),
        )
        .await?;
    }
    if let Some(on) = req.remote {
        let info = pairing
            .phones()
            .set_remote(&phone_id, on)
            .await
            .map_err(store_unavailable)?
            .ok_or_else(|| ApiError::from(ServiceError::NotFound("phone")))?;
        if on && !info.link_key {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "no_link_key",
                "this phone was paired without a link key; pair it again to give it remote access",
            ));
        }
        log(
            &app,
            Entry::new(
                ActorRef::from(&person),
                if on {
                    "phone.remote_on"
                } else {
                    "phone.remote_off"
                },
                Outcome::Ok,
            )
            .subject(phone_id.clone())
            .detail(json!({"via": "phone"})),
        )
        .await?;
        if let Some(link) = pairing.remote() {
            // Away from home (W-11): on turns the link on too, in the same
            // step; off never turns the link off.
            if on {
                link_on(&app, link, ActorRef::from(&person), "phone").await;
            }
            link.refresh().await;
        }
        phone = Some(info);
    }
    Ok(Json(json!({ "phone": phone })))
}

/// Close a phone's remote connections now (the Windows app's
/// **Disconnect**). Its remote access stays as it is.
async fn disconnect_remote(
    State(app): State<AppState>,
    person: Person,
    ext: Option<Extension<Arc<Pairing>>>,
    Path(phone_id): Path<String>,
) -> ApiResult<Json<Value>> {
    tray_only(
        &app,
        &person,
        HumanOnlyAction::RemoteLink,
        "POST /v1/phones/{phone_id}/disconnect-remote",
    )
    .await?;
    let pairing = pairing(ext)?;
    let known = pairing
        .phones()
        .list()
        .await
        .map_err(store_unavailable)?
        .iter()
        .any(|p| p.phone_id == phone_id);
    if !known {
        return Err(ServiceError::NotFound("phone").into());
    }
    let closed = pairing
        .remote()
        .map_or(0, |link| link.disconnect(&phone_id));
    log(
        &app,
        Entry::new(
            ActorRef::from(&person),
            "phone.remote_disconnected_by_tray",
            Outcome::Ok,
        )
        .subject(phone_id)
        .detail(json!({"closed": closed})),
    )
    .await?;
    Ok(Json(json!({ "closed": closed })))
}

async fn remove(
    State(app): State<AppState>,
    person: Person,
    ext: Option<Extension<Arc<Pairing>>>,
    Path(phone_id): Path<String>,
) -> ApiResult<StatusCode> {
    tray_only(
        &app,
        &person,
        HumanOnlyAction::RemovePhone,
        "DELETE /v1/phones/{phone_id}",
    )
    .await?;
    let removed = pairing(ext)?
        .phones()
        .remove(&phone_id)
        .await
        .map_err(store_unavailable)?;
    if !removed {
        return Err(ServiceError::NotFound("phone").into());
    }
    log(
        &app,
        Entry::new(ActorRef::from(&person), "phone.removed", Outcome::Ok).subject(phone_id),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
