//! Schema migrations, applied when the server opens its database.
//!
//! Plain SQL files under `services/api/migrations`, embedded at build time
//! and applied in order, each in its own `BEGIN IMMEDIATE` transaction (so
//! two processes never apply the same one). Applied versions are recorded in
//! `schema_migrations` with a checksum; a file that changed after it was
//! applied stops the server, and an existing database is never re-created.

use sha2::{Digest, Sha256};

use super::{Db, DbError};

/// One migration.
#[derive(Clone, Copy, Debug)]
pub struct Migration {
    /// Its version (the file's number).
    pub version: i64,
    /// Its name (the rest of the file name).
    pub name: &'static str,
    /// The SQL.
    pub sql: &'static str,
}

/// Every migration, in order. A package that adds tables adds its file here.
pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "local",
        sql: include_str!("../../migrations/0001_local.sql"),
    },
    Migration {
        version: 2,
        name: "hub",
        sql: include_str!("../../migrations/0002_hub.sql"),
    },
    Migration {
        version: 3,
        name: "jobs",
        sql: include_str!("../../migrations/0003_jobs.sql"),
    },
    Migration {
        version: 4,
        name: "assistant",
        sql: include_str!("../../migrations/0004_assistant.sql"),
    },
    Migration {
        version: 5,
        name: "projects",
        sql: include_str!("../../migrations/0005_projects.sql"),
    },
    Migration {
        version: 6,
        name: "logbook",
        sql: include_str!("../../migrations/0006_logbook.sql"),
    },
    Migration {
        version: 7,
        name: "workers",
        sql: include_str!("../../migrations/0007_workers.sql"),
    },
    Migration {
        version: 8,
        name: "designs",
        sql: include_str!("../../migrations/0008_designs.sql"),
    },
    Migration {
        version: 9,
        name: "assistant_providers",
        sql: include_str!("../../migrations/0009_assistant_providers.sql"),
    },
    Migration {
        version: 10,
        name: "slicing",
        sql: include_str!("../../migrations/0010_slicing.sql"),
    },
    Migration {
        version: 11,
        name: "event_designs",
        sql: include_str!("../../migrations/0011_event_designs.sql"),
    },
    Migration {
        version: 12,
        name: "design_outputs",
        sql: include_str!("../../migrations/0012_design_outputs.sql"),
    },
    Migration {
        version: 13,
        name: "routing",
        sql: include_str!("../../migrations/0013_routing.sql"),
    },
    Migration {
        version: 14,
        name: "remote_link",
        sql: include_str!("../../migrations/0014_remote_link.sql"),
    },
    Migration {
        version: 15,
        name: "local_grant",
        sql: include_str!("../../migrations/0015_local_grant.sql"),
    },
    Migration {
        version: 16,
        name: "usb_auto_add",
        sql: include_str!("../../migrations/0016_usb_auto_add.sql"),
    },
    Migration {
        version: 17,
        name: "agent_access",
        sql: include_str!("../../migrations/0017_agent_access.sql"),
    },
    Migration {
        version: 18,
        name: "upkeep",
        sql: include_str!("../../migrations/0018_upkeep.sql"),
    },
    Migration {
        version: 19,
        name: "printer_seen",
        sql: include_str!("../../migrations/0019_printer_seen.sql"),
    },
];

fn checksum(sql: &str) -> String {
    Sha256::digest(sql.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Apply every pending migration in [`MIGRATIONS`]. Returns the versions
/// applied now (empty when the database is up to date).
pub async fn run(db: &Db) -> Result<Vec<i64>, DbError> {
    run_list(db, MIGRATIONS).await
}

/// Apply every pending migration of `list` (tests pass their own).
pub async fn run_list(db: &Db, list: &[Migration]) -> Result<Vec<i64>, DbError> {
    sqlx::raw_sql(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
             version     INTEGER PRIMARY KEY,
             name        TEXT NOT NULL,
             checksum    TEXT NOT NULL,
             applied_at  INTEGER NOT NULL DEFAULT (unixepoch())
         ) STRICT;",
    )
    .execute(db.pool())
    .await?;

    let mut done = Vec::new();
    for m in list {
        let sum = checksum(m.sql);
        let mut tx = db.write().await?;
        let applied: Option<(String,)> =
            sqlx::query_as("SELECT checksum FROM schema_migrations WHERE version = ?")
                .bind(m.version)
                .fetch_optional(&mut *tx)
                .await?;
        match applied {
            Some((old,)) if old == sum => {
                tx.rollback().await?;
                continue;
            }
            Some(_) => {
                tx.rollback().await?;
                return Err(DbError::Migration(format!(
                    "migration {} ({}) changed after it was applied",
                    m.version, m.name
                )));
            }
            None => {}
        }
        sqlx::raw_sql(sqlx::AssertSqlSafe(m.sql))
            .execute(&mut *tx)
            .await
            .map_err(|e| DbError::Migration(format!("{} ({}): {e}", m.version, m.name)))?;
        sqlx::query("INSERT INTO schema_migrations (version, name, checksum) VALUES (?, ?, ?)")
            .bind(m.version)
            .bind(m.name)
            .bind(&sum)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        tracing::info!(version = m.version, name = m.name, "migration applied");
        done.push(m.version);
    }
    Ok(done)
}

#[cfg(test)]
#[path = "migrate_0012_tests.rs"]
mod tests_0012;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrations_are_in_order_and_unique() {
        assert!(MIGRATIONS.windows(2).all(|w| w[0].version < w[1].version));
        assert!(MIGRATIONS.iter().all(|m| !m.sql.trim().is_empty()));
    }
}
