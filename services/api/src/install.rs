//! The install (ADR-0028): one data set on the control PC, created at first
//! start. There is no sign-up: [`bootstrap`] writes the install row, the
//! install settings layer and the Refab Assistant's grant (its identity;
//! its scopes are the install's access level, ADR-0059), once, and returns the install on every later start.

use refab_config::AgentGrant;
use refab_protocol::{AccountId, UserId};
use serde::Serialize;
use serde_json::json;

use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::db::Db;
use crate::error::ServiceError;
use crate::grants;
use crate::ids;
use crate::principal::AgentKind;

/// The install's fixed IDs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Install {
    /// The ID the protocol's `account_id` token field carries (ADR-0028).
    pub install_id: AccountId,
    /// The ID refab-config names the person by (`Actor::User`, the bed-clear
    /// acknowledgment) until that crate drops users.
    pub person_id: UserId,
}

/// The PC's time zone as an IANA name the bundled database knows
/// (`configuration.md`, `time_zone`; ADR-0049), or `None` when it cannot be
/// read or the database does not know it.
pub fn pc_time_zone() -> Option<String> {
    let tz = jiff::tz::TimeZone::try_system().ok()?;
    let name = tz.iana_name()?;
    jiff::tz::TimeZone::get(name).ok()?;
    Some(name.to_owned())
}

/// The install, created on first start, with the PC's time zone.
pub async fn bootstrap(db: &Db) -> Result<Install, ServiceError> {
    bootstrap_with_time_zone(db, pc_time_zone()).await
}

/// [`bootstrap`] with the time zone given: at first start the install
/// settings layer holds it as `time_zone` (`null` stays unset); later starts
/// leave the layer alone, so a person's change is kept.
pub async fn bootstrap_with_time_zone(
    db: &Db,
    time_zone: Option<String>,
) -> Result<Install, ServiceError> {
    let mut tx = db.write().await?;
    let row: Option<(String, String)> =
        sqlx::query_as("SELECT install_id, person_id FROM install WHERE singleton = 1")
            .fetch_optional(&mut *tx)
            .await?;
    if let Some((install_id, person_id)) = row {
        tx.rollback().await?;
        return Ok(Install {
            install_id: AccountId::parse(&install_id).map_err(ServiceError::internal)?,
            person_id: UserId::parse(&person_id).map_err(ServiceError::internal)?,
        });
    }
    let install = Install {
        install_id: ids::account(),
        person_id: ids::user(),
    };
    sqlx::query(
        "INSERT INTO install (singleton, install_id, person_id, created_at) VALUES (1, ?, ?, unixepoch())",
    )
    .bind(install.install_id.as_str())
    .bind(install.person_id.as_str())
    .execute(&mut *tx)
    .await?;
    let settings = match &time_zone {
        Some(name) => json!({ "time_zone": name }),
        None => json!({}),
    };
    sqlx::query(
        "INSERT INTO settings_layers (scope, scope_id, settings, version, updated_at)
         VALUES ('install', 'install', ?, 0, unixepoch())",
    )
    .bind(settings.to_string())
    .execute(&mut *tx)
    .await?;
    let assistant = AgentGrant::refab_assistant(ids::agent());
    grants::insert(&mut tx, &assistant, AgentKind::Assistant).await?;
    activity::record(
        &mut tx,
        Entry::new(ActorRef::system(), "install.created", Outcome::Ok)
            .subject(install.install_id.as_str())
            .detail(json!({ "time_zone": time_zone })),
    )
    .await?;
    activity::record(
        &mut tx,
        Entry::new(ActorRef::system(), "grant.created", Outcome::Ok)
            .subject(assistant.agent_id.as_str())
            .detail(json!({"kind": "assistant"})),
    )
    .await?;
    tx.commit().await?;
    tracing::info!(install = %install.install_id, "install created");
    Ok(install)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::listen::testing::TempDir;

    async fn install_layer(db: &Db) -> serde_json::Value {
        let mut tx = db.write().await.unwrap();
        let (settings,): (String,) = sqlx::query_as(
            "SELECT settings FROM settings_layers WHERE scope = 'install' AND scope_id = 'install'",
        )
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        tx.rollback().await.unwrap();
        serde_json::from_str(&settings).unwrap()
    }

    /// First start writes the PC's zone; a later start keeps the layer as it
    /// is, so a person's change is not overwritten (`configuration.md`).
    #[tokio::test]
    async fn first_start_sets_the_pcs_time_zone_once() {
        let dir = TempDir::new("install-tz");
        let db = Db::open(&dir.0.join("refab.db")).await.unwrap();
        let first = bootstrap_with_time_zone(&db, Some("Europe/London".into()))
            .await
            .unwrap();
        assert_eq!(install_layer(&db).await["time_zone"], "Europe/London");
        let again = bootstrap_with_time_zone(&db, Some("Asia/Tokyo".into()))
            .await
            .unwrap();
        assert_eq!(first, again);
        assert_eq!(install_layer(&db).await["time_zone"], "Europe/London");
    }

    /// A zone that cannot be read leaves `time_zone` unset, so the checks
    /// that need it fail closed (`time_zone_unknown`).
    #[tokio::test]
    async fn an_unreadable_zone_stays_unset() {
        let dir = TempDir::new("install-no-tz");
        let db = Db::open(&dir.0.join("refab.db")).await.unwrap();
        bootstrap_with_time_zone(&db, None).await.unwrap();
        assert!(install_layer(&db).await.get("time_zone").is_none());
    }

    /// What the PC reports is a name the bundled database knows, or nothing.
    #[test]
    fn the_pcs_zone_is_known_to_the_bundled_database() {
        if let Some(name) = pc_time_zone() {
            assert!(jiff::tz::TimeZone::get(&name).is_ok(), "{name}");
        }
    }
}
