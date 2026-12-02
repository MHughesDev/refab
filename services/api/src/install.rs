//! The install (ADR-0028): one data set on the control PC, created at first
//! start. There is no sign-up: [`bootstrap`] writes the install row, the
//! install settings layer and the Refab Assistant's grant (default scopes,
//! never `raw_gcode`), once, and returns the install on every later start.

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

/// The install, created on first start.
pub async fn bootstrap(db: &Db) -> Result<Install, ServiceError> {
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
    sqlx::query(
        "INSERT INTO settings_layers (scope, scope_id, settings, version, updated_at)
         VALUES ('install', 'install', '{}', 0, unixepoch())",
    )
    .execute(&mut *tx)
    .await?;
    let assistant = AgentGrant::refab_assistant(ids::agent());
    grants::insert(&mut tx, &assistant, AgentKind::Assistant).await?;
    activity::record(
        &mut tx,
        Entry::new(ActorRef::system(), "install.created", Outcome::Ok)
            .subject(install.install_id.as_str()),
    )
    .await?;
    activity::record(
        &mut tx,
        Entry::new(ActorRef::system(), "grant.created", Outcome::Ok)
            .subject(assistant.agent_id.as_str())
            .detail(json!({"kind": "assistant", "scopes": assistant.scopes})),
    )
    .await?;
    tx.commit().await?;
    tracing::info!(install = %install.install_id, "install created");
    Ok(install)
}
