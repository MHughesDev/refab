//! Postgres: the API's pool, tenant transactions and migrations (ADR-0009).
//!
//! The API connects as a role that is not the schema owner, not a superuser
//! and cannot bypass row-level security; [`Db::connect`] refuses to start
//! otherwise. Every query runs inside [`Db::tenant`]: a transaction with
//! `app.account_id` set locally, which every table's policy compares with the
//! row's `account_id`. Migrations run separately, as the owner
//! ([`migrate::run`], `refab-api migrate`, `DATABASE_URL_DIRECT`).

pub mod migrate;

use std::str::FromStr;
use std::time::Duration;

use refab_protocol::{AccountId, Timestamp};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{ConnectOptions, PgPool, Postgres, Transaction};

/// A transaction bound to one account.
pub type Tx = Transaction<'static, Postgres>;

/// Why the database could not be used.
#[derive(Debug)]
pub enum DbError {
    /// A query or connection failed.
    Sql(sqlx::Error),
    /// The configured role could bypass row-level security.
    UnsafeRole(String),
}

impl std::fmt::Display for DbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DbError::Sql(e) => write!(f, "database error: {e}"),
            DbError::UnsafeRole(why) => write!(f, "refusing to use this database role: {why}"),
        }
    }
}

impl std::error::Error for DbError {}

impl From<sqlx::Error> for DbError {
    fn from(e: sqlx::Error) -> Self {
        DbError::Sql(e)
    }
}

/// Connection options from a URL, with statement logging off: SQL text and
/// timings stay out of the logs (parameters are never logged by sqlx).
pub fn options(url: &str) -> Result<PgConnectOptions, sqlx::Error> {
    Ok(PgConnectOptions::from_str(url)?
        .log_statements(log::LevelFilter::Off)
        .log_slow_statements(log::LevelFilter::Off, Duration::from_secs(3600))
        .application_name("refab-api"))
}

/// The API's database handle.
#[derive(Clone, Debug)]
pub struct Db {
    pool: PgPool,
}

impl Db {
    /// Connect as the API's role and check it cannot bypass row-level
    /// security.
    pub async fn connect(url: &str, max_connections: u32) -> Result<Self, DbError> {
        let pool = PgPoolOptions::new()
            .max_connections(max_connections)
            .acquire_timeout(Duration::from_secs(10))
            .connect_with(options(url)?)
            .await?;
        check_role(&pool).await?;
        Ok(Db { pool })
    }

    /// A pool that connects only when first used, without the role check.
    /// For tests whose requests are refused before they reach the database
    /// (authentication failures); never for serving.
    pub fn lazy_unchecked(url: &str) -> Result<Self, DbError> {
        let pool = PgPoolOptions::new()
            .max_connections(1)
            .acquire_timeout(Duration::from_secs(1))
            .connect_lazy_with(options(url)?);
        Ok(Db { pool })
    }

    /// The pool, for code that sets its own tenant (tests, the sign-in
    /// lookup).
    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// Begin a transaction for `account`: every row read or written in it
    /// must belong to that account.
    pub async fn tenant(&self, account: &AccountId) -> Result<Tx, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("SELECT set_config('app.account_id', $1, true)")
            .bind(account.as_str())
            .execute(&mut *tx)
            .await?;
        Ok(tx)
    }

    /// Begin a transaction with no tenant: it sees no tenant row. Used only
    /// to call the sign-in lookup function.
    pub async fn untenanted(&self) -> Result<Tx, sqlx::Error> {
        self.pool.begin().await
    }
}

/// Refuse a role that is a superuser, has BYPASSRLS (itself or through a
/// role it belongs to), or owns any table in `public`.
pub async fn check_role(pool: &PgPool) -> Result<(), DbError> {
    let (user, unsafe_roles, owned): (String, Vec<String>, Vec<String>) = sqlx::query_as(
        "SELECT current_user::text,
                coalesce((SELECT array_agg(r.rolname::text) FROM pg_roles r
                          WHERE (r.rolsuper OR r.rolbypassrls)
                            AND pg_has_role(current_user, r.oid, 'MEMBER')), '{}'),
                coalesce((SELECT array_agg(c.relname::text) FROM pg_class c
                          JOIN pg_namespace n ON n.oid = c.relnamespace
                          WHERE n.nspname = 'public' AND c.relkind IN ('r', 'p')
                            AND pg_has_role(current_user, c.relowner, 'MEMBER')), '{}')",
    )
    .fetch_one(pool)
    .await?;
    if !unsafe_roles.is_empty() {
        return Err(DbError::UnsafeRole(format!(
            "{user} is or belongs to a superuser or BYPASSRLS role ({})",
            unsafe_roles.join(", ")
        )));
    }
    if !owned.is_empty() {
        return Err(DbError::UnsafeRole(format!(
            "{user} owns tables ({}); connect as the app role, not the owner",
            owned.join(", ")
        )));
    }
    Ok(())
}

/// A protocol timestamp as SQL `timestamptz` input (Unix seconds).
pub fn ts(t: Timestamp) -> f64 {
    t.unix_seconds() as f64
}

/// A `timestamptz` read as Unix seconds (`extract(epoch …)::bigint`) back
/// into a protocol timestamp.
pub fn from_epoch(seconds: i64) -> Timestamp {
    Timestamp::from_unix_seconds(seconds).unwrap_or(Timestamp::MIN)
}
