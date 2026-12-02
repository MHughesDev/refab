//! Schema migrations, run as the owner (`DATABASE_URL_DIRECT`).
//!
//! Plain SQL files under `services/api/migrations`, embedded at build time
//! and applied in order, each in its own transaction. Applied versions are
//! recorded in `refab_internal.schema_migrations` with a checksum; a changed
//! file that was already applied stops the run. The bookkeeping schema is
//! the owner's alone: the API's role cannot read it, and it holds no tenant
//! data, so it is the one table outside the account_id rule.

use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection};

use super::options;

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
pub const MIGRATIONS: &[Migration] = &[Migration {
    version: 1,
    name: "foundation",
    sql: include_str!("../../migrations/0001_foundation.sql"),
}];

/// Lock key so two runners never migrate at once.
const LOCK_KEY: i64 = 0x7265_6661_625f_6d69; // "refab_mi"

fn checksum(sql: &str) -> String {
    Sha256::digest(sql.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Apply every pending migration. Returns the versions applied now.
pub async fn run(owner_url: &str) -> Result<Vec<i64>, sqlx::Error> {
    let mut conn = PgConnection::connect_with(&options(owner_url)?).await?;
    let result = run_on(&mut conn).await;
    let _ = conn.close().await;
    result
}

async fn run_on(conn: &mut PgConnection) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(LOCK_KEY)
        .execute(&mut *conn)
        .await?;
    let out = apply_pending(conn).await;
    sqlx::query("SELECT pg_advisory_unlock($1)")
        .bind(LOCK_KEY)
        .execute(&mut *conn)
        .await?;
    out
}

async fn apply_pending(conn: &mut PgConnection) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::raw_sql(
        "CREATE SCHEMA IF NOT EXISTS refab_internal;
         REVOKE ALL ON SCHEMA refab_internal FROM PUBLIC;
         CREATE TABLE IF NOT EXISTS refab_internal.schema_migrations (
             version     bigint PRIMARY KEY,
             name        text NOT NULL,
             checksum    text NOT NULL,
             applied_at  timestamptz NOT NULL DEFAULT now()
         );",
    )
    .execute(&mut *conn)
    .await?;

    let applied: Vec<(i64, String)> =
        sqlx::query_as("SELECT version, checksum FROM refab_internal.schema_migrations")
            .fetch_all(&mut *conn)
            .await?;

    let mut done = Vec::new();
    for m in MIGRATIONS {
        let sum = checksum(m.sql);
        if let Some((_, old)) = applied.iter().find(|(v, _)| *v == m.version) {
            if *old != sum {
                return Err(sqlx::Error::Protocol(format!(
                    "migration {} ({}) changed after it was applied",
                    m.version, m.name
                )));
            }
            continue;
        }
        let mut tx = conn.begin().await?;
        sqlx::raw_sql(m.sql).execute(&mut *tx).await?;
        sqlx::query(
            "INSERT INTO refab_internal.schema_migrations (version, name, checksum) VALUES ($1, $2, $3)",
        )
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
mod tests {
    use super::*;

    #[test]
    fn migrations_are_in_order_and_unique() {
        assert!(MIGRATIONS.windows(2).all(|w| w[0].version < w[1].version));
        assert!(MIGRATIONS.iter().all(|m| !m.sql.trim().is_empty()));
    }
}
