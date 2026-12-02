//! The database file: migrations apply once, on an existing database they
//! change nothing, and a migration edited after it was applied is refused.

mod common;

use common::TempDir;
use refab_api::db::migrate::{self, MIGRATIONS, Migration};
use refab_api::db::{Db, DbError};

async fn count(db: &Db, sql: &str) -> i64 {
    let (n,): (i64,) = sqlx::query_as(sqlx::AssertSqlSafe(sql.to_owned()))
        .fetch_one(db.pool())
        .await
        .unwrap();
    n
}

#[tokio::test]
async fn migrations_idempotent_on_existing_db() {
    let data = TempDir::new("db");
    let path = data.0.join("refab.db");

    // First start: the schema and the install are created.
    let db = Db::open(&path).await.unwrap();
    let install = refab_api::install::bootstrap(&db).await.unwrap();
    let mut tx = db.write().await.unwrap();
    let device = refab_api::fleet::create_device(&mut tx, "Workshop PC", None)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        count(&db, "SELECT count(*) FROM schema_migrations").await,
        MIGRATIONS.len() as i64
    );
    let schema = common::tables(&db).await;
    let rows = common::dump_all_rows(&db).await;
    // Running them again applies nothing.
    assert_eq!(migrate::run(&db).await.unwrap(), Vec::<i64>::new());
    db.close().await;

    // Later starts on the same file: nothing re-applied, nothing lost.
    for _ in 0..2 {
        let db = Db::open(&path).await.unwrap();
        assert_eq!(migrate::run(&db).await.unwrap(), Vec::<i64>::new());
        assert_eq!(common::tables(&db).await, schema);
        assert_eq!(common::dump_all_rows(&db).await, rows);
        assert_eq!(refab_api::install::bootstrap(&db).await.unwrap(), install);
        assert_eq!(
            count(&db, "SELECT count(*) FROM agent_grants").await,
            1,
            "one Assistant, however often the server starts"
        );
        let (name,): (String,) = sqlx::query_as("SELECT name FROM devices WHERE device_id = ?")
            .bind(device.as_str())
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(name, "Workshop PC");
        db.close().await;
    }

    // A new migration is applied once, on top of the existing data.
    let db = Db::open(&path).await.unwrap();
    let mut list = MIGRATIONS.to_vec();
    list.push(Migration {
        version: 900,
        name: "test_extra",
        sql: "CREATE TABLE test_extra (x INTEGER NOT NULL) STRICT;",
    });
    assert_eq!(migrate::run_list(&db, &list).await.unwrap(), vec![900]);
    assert_eq!(
        migrate::run_list(&db, &list).await.unwrap(),
        Vec::<i64>::new()
    );
    assert_eq!(count(&db, "SELECT count(*) FROM test_extra").await, 0);

    // A migration that fails leaves no trace and is not recorded.
    let failing = [Migration {
        version: 901,
        name: "test_failing",
        sql: "CREATE TABLE test_half (x INTEGER) STRICT; INSERT INTO no_such_table VALUES (1);",
    }];
    assert!(migrate::run_list(&db, &failing).await.is_err());
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM schema_migrations WHERE version = 901"
        )
        .await,
        0
    );
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM sqlite_master WHERE name = 'test_half'"
        )
        .await,
        0
    );

    // A migration edited after it was applied stops the server.
    let edited = [Migration {
        version: 900,
        name: "test_extra",
        sql: "CREATE TABLE test_extra (x INTEGER NOT NULL, y TEXT) STRICT;",
    }];
    match migrate::run_list(&db, &edited).await {
        Err(DbError::Migration(msg)) => assert!(msg.contains("changed"), "{msg}"),
        other => panic!("expected a migration error, got {other:?}"),
    }
    db.close().await;

    // The real list still opens it.
    let db = Db::open(&path).await.unwrap();
    assert_eq!(refab_api::install::bootstrap(&db).await.unwrap(), install);
    db.close().await;
}
