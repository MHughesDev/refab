//! The inputs of a policy decision (safety policy, "Server policy (layer
//! 1)"): who asks, the printer's resolved settings, its last reported state
//! and local opt-in, and the install (kill switch, local time). Gathered
//! here, decided by `refab-policy`; nothing here decides.

use std::sync::Arc;

use refab_config::{
    Layer, LayerStack, LocalPrinterSettings, ResolvedInstall, ResolvedPrinter, Scope,
};
use refab_policy::{Actor, InstallFacts, Via};
use refab_protocol::events::PrinterState;
use refab_protocol::{DeviceId, PrinterId, Timestamp, UserId};
use serde_json::{Map, Value};

use crate::db::Tx;
use crate::error::ServiceError;
use crate::grants;
use crate::listen::conns::Connections;
use crate::pairing::Phones;
use crate::principal::{Person, PersonVia, Principal};
use crate::state::AppState;

/// A printer of this install as the server knows it now.
#[derive(Clone, Debug)]
pub(crate) struct PrinterCtx {
    pub printer_id: PrinterId,
    pub device_id: DeviceId,
    pub name: String,
    pub settings: ResolvedPrinter,
    pub local: LocalPrinterSettings,
    pub state: PrinterState,
}

async fn layer_map(tx: &mut Tx, scope: &str, id: &str) -> Result<Map<String, Value>, ServiceError> {
    let row: Option<(String,)> =
        sqlx::query_as("SELECT settings FROM settings_layers WHERE scope = ? AND scope_id = ?")
            .bind(scope)
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?;
    Ok(match row.and_then(|(s,)| serde_json::from_str(&s).ok()) {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    })
}

fn layer(
    scope: Scope,
    printer: Option<PrinterId>,
    map: Map<String, Value>,
) -> Result<Layer, ServiceError> {
    Layer::from_map(scope, printer, map)
        .map_err(|r| ServiceError::Internal(format!("a stored settings layer is invalid: {r}")))
}

/// The install layer alone.
pub(crate) async fn install_stack(tx: &mut Tx) -> Result<LayerStack, ServiceError> {
    let install = layer(
        Scope::Install,
        None,
        layer_map(tx, "install", "install").await?,
    )?;
    LayerStack::new(vec![install]).map_err(ServiceError::internal)
}

/// A printer's settings stack: install, its bridge, the printer.
pub(crate) async fn printer_stack(
    tx: &mut Tx,
    printer: &PrinterId,
    device: &DeviceId,
) -> Result<LayerStack, ServiceError> {
    let install = layer(
        Scope::Install,
        None,
        layer_map(tx, "install", "install").await?,
    )?;
    let bridge = layer(
        Scope::Bridge,
        None,
        layer_map(tx, "bridge", device.as_str()).await?,
    )?;
    let p = layer(
        Scope::Printer,
        Some(printer.clone()),
        layer_map(tx, "printer", printer.as_str()).await?,
    )?;
    LayerStack::new(vec![install, bridge, p]).map_err(ServiceError::internal)
}

/// The install's resolved settings.
pub(crate) async fn install_settings(tx: &mut Tx) -> Result<ResolvedInstall, ServiceError> {
    install_stack(tx)
        .await?
        .resolve()
        .install()
        .map_err(|v| ServiceError::Internal(format!("install settings break {} rule(s)", v.len())))
}

/// A printer of this install, or `None` if it does not exist (or was
/// removed). Its settings must resolve: a printer whose settings break a
/// rule is refused every physical action by the caller.
pub(crate) async fn printer_ctx(
    tx: &mut Tx,
    printer: &PrinterId,
) -> Result<Option<PrinterCtx>, ServiceError> {
    let row: Option<(String, String, Option<String>, Option<String>)> = sqlx::query_as(concat!(
        "SELECT p.device_id, ",
        crate::fleet::display_name_sql!(),
        ", s.state, s.local_settings
         FROM printers p LEFT JOIN printer_shadow s ON s.printer_id = p.printer_id
         WHERE p.printer_id = ? AND p.removed_at IS NULL",
    ))
    .bind(printer.as_str())
    .fetch_optional(&mut **tx)
    .await?;
    let Some((device, name, state, local)) = row else {
        return Ok(None);
    };
    let device_id = DeviceId::parse(&device).map_err(ServiceError::internal)?;
    let settings = printer_stack(tx, printer, &device_id)
        .await?
        .resolve()
        .printer()
        .map_err(|v| ServiceError::Conflict {
            code: "printer_settings_invalid",
            message: format!(
                "the printer's settings break {} rule(s); fix them in the app or the tray",
                v.len()
            ),
        })?;
    let state = state
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(PrinterState::Offline);
    let local = local
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    Ok(Some(PrinterCtx {
        printer_id: printer.clone(),
        device_id,
        name,
        settings,
        local,
        state,
    }))
}

/// The UTC offset of an IANA time zone at `now` (daylight saving included),
/// from the bundled time-zone database. An unknown or missing name is
/// `None`: the policy then refuses starts inside a schedule or quiet hours,
/// and allowed hours cannot hold (the safe direction).
pub(crate) fn utc_offset_s(tz: Option<&str>, now: Timestamp) -> Option<i32> {
    let tz = jiff::tz::TimeZone::get(tz?).ok()?;
    let at = jiff::Timestamp::from_second(now.unix_seconds()).ok()?;
    Some(tz.to_offset(at).seconds())
}

/// The install facts at `now`.
pub(crate) async fn install_facts(
    tx: &mut Tx,
    now: Timestamp,
) -> Result<InstallFacts, ServiceError> {
    let settings = install_settings(tx).await?;
    Ok(InstallFacts {
        kill_switch: crate::kill_switch::engaged(tx).await?,
        utc_offset_s: utc_offset_s(settings.time_zone.as_deref(), now),
    })
}

/// A paired phone's person ID, or `None` if it is not paired (removed).
pub(crate) async fn phone_user(
    app: &AppState,
    phone_id: &str,
) -> Result<Option<UserId>, ServiceError> {
    let phones = Phones::new(
        app.secrets.clone(),
        app.clock.clone(),
        Arc::new(Connections::default()),
    );
    let list = phones
        .list()
        .await
        .map_err(|e| ServiceError::Unavailable(e.to_string()))?;
    Ok(list
        .into_iter()
        .find(|p| p.phone_id == phone_id)
        .and_then(|p| UserId::parse(&p.user_id).ok()))
}

/// The policy's actor for a person: the tray (the install's fixed person
/// ID) or a paired phone (its own person ID; removed if it is no longer
/// paired).
pub(crate) async fn person_actor(app: &AppState, person: &Person) -> Result<Actor, ServiceError> {
    Ok(match person.via() {
        PersonVia::Tray => Actor::tray(app.install.person_id.clone()),
        PersonVia::Phone(id) => match phone_user(app, id).await? {
            Some(user) => Actor::phone(user),
            None => Actor::Person {
                user: app.install.person_id.clone(),
                via: Via::Phone { removed: true },
            },
        },
    })
}

/// The policy's actor for a principal. An agent's grant is loaded afresh,
/// so a revoked or suspended grant counts at once.
pub(crate) async fn actor(app: &AppState, who: &Principal) -> Result<Actor, ServiceError> {
    match who {
        Principal::Person(p) => person_actor(app, p).await,
        Principal::Agent(a) => {
            let mut tx = app.db.read().await?;
            let grant = grants::get(&mut tx, a.agent_id()).await?;
            tx.rollback().await?;
            Ok(match grant {
                Some(g) => Actor::Agent(g.grant),
                None => Actor::Unauthenticated,
            })
        }
    }
}

/// The policy's actor for whoever asked to print a job, as they stand now:
/// an agent's grant is loaded afresh (a suspended or revoked grant counts at
/// once); a phone that is no longer paired is removed.
pub(crate) async fn requester(
    app: &AppState,
    job: &super::store::JobRow,
) -> Result<Actor, ServiceError> {
    let (Some(kind), Some(id)) = (
        job.requested_by_kind.as_deref(),
        job.requested_by_id.as_deref(),
    ) else {
        return Ok(Actor::Unauthenticated);
    };
    match kind {
        "agent" => {
            let Ok(agent) = refab_protocol::AgentId::parse(id) else {
                return Ok(Actor::Unauthenticated);
            };
            let mut tx = app.db.read().await?;
            let grant = grants::get(&mut tx, &agent).await?;
            tx.rollback().await?;
            Ok(grant.map_or(Actor::Unauthenticated, |g| Actor::Agent(g.grant)))
        }
        "person" => {
            let via = match id.strip_prefix("phone:") {
                Some(phone) => PersonVia::Phone(phone.to_owned()),
                None => PersonVia::Tray,
            };
            person_actor(app, &Person::new(via, app.install.person_id.clone())).await
        }
        _ => Ok(Actor::Unauthenticated),
    }
}

/// A name for people of whoever asked: an agent grant's name, or "Tray" /
/// "Phone" for a person.
pub(crate) async fn requester_name(
    tx: &mut Tx,
    kind: &str,
    id: Option<&str>,
) -> Result<String, ServiceError> {
    Ok(match (kind, id) {
        ("agent", Some(id)) => match refab_protocol::AgentId::parse(id) {
            Ok(agent) => grants::get(tx, &agent)
                .await?
                .map_or_else(|| id.to_owned(), |g| g.grant.name),
            Err(_) => id.to_owned(),
        },
        ("person", Some(id)) if id.starts_with("phone:") => "Phone".into(),
        ("person", _) => "Tray".into(),
        _ => "Refab".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_offsets_from_the_bundled_database() {
        let winter: Timestamp = "2026-01-15T12:00:00Z".parse().unwrap();
        let summer: Timestamp = "2026-07-15T12:00:00Z".parse().unwrap();
        assert_eq!(utc_offset_s(Some("UTC"), winter), Some(0));
        assert_eq!(utc_offset_s(Some("Etc/GMT+5"), winter), Some(-5 * 3600));
        assert_eq!(utc_offset_s(Some("Etc/GMT-2"), winter), Some(2 * 3600));
        // Daylight saving follows the date asked about.
        assert_eq!(utc_offset_s(Some("Europe/Berlin"), winter), Some(3600));
        assert_eq!(utc_offset_s(Some("Europe/Berlin"), summer), Some(2 * 3600));
        assert_eq!(
            utc_offset_s(Some("America/New_York"), winter),
            Some(-5 * 3600)
        );
        assert_eq!(
            utc_offset_s(Some("America/New_York"), summer),
            Some(-4 * 3600)
        );
        assert_eq!(utc_offset_s(Some("Asia/Kolkata"), summer), Some(19800));
        // Unknown names stay unknown (the safe direction).
        assert_eq!(utc_offset_s(Some("Mars/Olympus_Mons"), winter), None);
        assert_eq!(utc_offset_s(Some("Etc/GMT+99"), winter), None);
        assert_eq!(utc_offset_s(Some(""), winter), None);
        assert_eq!(utc_offset_s(None, winter), None);
    }
}
