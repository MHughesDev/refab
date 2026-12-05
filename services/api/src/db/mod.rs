//! SQLite: the server's one database on the control PC (ADR-0028).
//!
//! One file under the data folder holds the install's data. [`Db::open`]
//! creates it if needed and applies pending migrations before anything else
//! uses it. The database runs in WAL mode with foreign keys on. Writes go
//! through [`Db::write`], a `BEGIN IMMEDIATE` transaction, so a writer takes
//! the lock up front and waits (`busy_timeout`) instead of failing halfway;
//! reads may use [`Db::read`].

pub mod migrate;

use std::path::Path;
use std::time::Duration;

use refab_protocol::Timestamp;
use sqlx::sqlite::{
    SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions, SqliteSynchronous,
};
use sqlx::{ConnectOptions, Sqlite, Transaction};

/// A database transaction.
pub type Tx = Transaction<'static, Sqlite>;

/// Why the database could not be opened.
#[derive(Debug)]
pub enum DbError {
    /// A query or connection failed.
    Sql(sqlx::Error),
    /// A migration could not be applied.
    Migration(String),
}

impl std::fmt::Display for DbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DbError::Sql(e) => write!(f, "database error: {e}"),
            DbError::Migration(why) => write!(f, "migration failed: {why}"),
        }
    }
}

impl std::error::Error for DbError {}

impl From<sqlx::Error> for DbError {
    fn from(e: sqlx::Error) -> Self {
        DbError::Sql(e)
    }
}

/// Connection options for the database file, with statement logging off:
/// SQL text and timings stay out of the logs (parameters are never logged by
/// sqlx).
pub fn options(path: &Path) -> SqliteConnectOptions {
    SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(10))
        .log_statements(log::LevelFilter::Off)
        .log_slow_statements(log::LevelFilter::Off, Duration::from_secs(3600))
}

/// How long a caller waits for a pooled connection. On the PC a wait this
/// long means something is stuck, so the request fails. The crate's own
/// tests run many databases at once on shared CI machines, where opening a
/// fresh file has been seen to take longer than 10 s, so they wait longer.
const ACQUIRE_TIMEOUT: Duration = if cfg!(test) {
    Duration::from_secs(60)
} else {
    Duration::from_secs(10)
};

/// The server's database handle.
#[derive(Clone, Debug)]
pub struct Db {
    pool: SqlitePool,
}

impl Db {
    /// Open (or create) the database at `path` and apply pending migrations.
    pub async fn open(path: &Path) -> Result<Self, DbError> {
        if let Some(dir) = path.parent()
            && !dir.as_os_str().is_empty()
        {
            std::fs::create_dir_all(dir)
                .map_err(|e| DbError::Migration(format!("cannot create {}: {e}", dir.display())))?;
        }
        let pool = SqlitePoolOptions::new()
            .max_connections(4)
            .acquire_timeout(ACQUIRE_TIMEOUT)
            .connect_with(options(path))
            .await?;
        let db = Db { pool };
        migrate::run(&db).await?;
        Ok(db)
    }

    /// Open (or create) the database at `path` with only the migrations up
    /// to version `last` applied: a database as an older server left it.
    #[cfg(test)]
    pub(crate) async fn open_through(path: &Path, last: i64) -> Result<Self, DbError> {
        let pool = SqlitePoolOptions::new()
            .max_connections(4)
            .acquire_timeout(ACQUIRE_TIMEOUT)
            .connect_with(options(path))
            .await?;
        let db = Db { pool };
        let upto: Vec<migrate::Migration> = migrate::MIGRATIONS
            .iter()
            .copied()
            .filter(|m| m.version <= last)
            .collect();
        migrate::run_list(&db, &upto).await?;
        Ok(db)
    }

    /// The pool, for tests and tools.
    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Begin a write transaction (`BEGIN IMMEDIATE`).
    pub async fn write(&self) -> Result<Tx, sqlx::Error> {
        self.pool.begin_with("BEGIN IMMEDIATE").await
    }

    /// Begin a read transaction (a consistent snapshot; it must not write).
    pub async fn read(&self) -> Result<Tx, sqlx::Error> {
        self.pool.begin().await
    }

    /// Close every connection (checkpointing the WAL).
    pub async fn close(&self) {
        self.pool.close().await;
    }
}

/// A protocol timestamp as stored (Unix seconds).
pub fn ts(t: Timestamp) -> i64 {
    t.unix_seconds()
}

/// Stored Unix seconds back into a protocol timestamp.
pub fn from_epoch(seconds: i64) -> Timestamp {
    Timestamp::from_unix_seconds(seconds).unwrap_or(Timestamp::MIN)
}
