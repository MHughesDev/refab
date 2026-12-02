//! Tenant isolation in Postgres (ADR-0009): every table has `account_id`
//! under forced row-level security, and the API's role cannot get around it.
//!
//! The `rls_blocks_cross_account_*` tests are table-driven over every table
//! in `public`, read from the catalog: a table added later is covered
//! automatically, and the test fails until the fixture below puts a row in it.

mod common;

use axum::http::{Method, StatusCode};
use common::Harness;
use refab_protocol::AccountId;
use refab_protocol::events::{LocalSettings, PrinterSnapshot, PrinterState, StateSnapshot};
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, PgPool};

/// The tables migration 0001 creates.
const KNOWN_TABLES: &[&str] = &[
    "accounts",
    "activity",
    "agent_grants",
    "devices",
    "files",
    "printer_shadow",
    "printers",
    "settings_layers",
    "settings_versions",
    "users",
];

macro_rules! harness {
    () => {
        match Harness::new().await {
            Some(h) => h,
            None => return,
        }
    };
}

/// An account with at least one row in every table.
async fn seeded_account(h: &Harness, tag: &str) -> AccountId {
    let (token, account, _) = h.sign_up(tag).await;
    let device = h.pair_bridge(&account).await;
    let printer = h.add_printer(&token, &device, None).await;
    // Shadow state, as the Device Hub would write it from a snapshot.
    let mut tx = h.app.db.tenant(&account).await.unwrap();
    let snapshot = StateSnapshot {
        printers: vec![PrinterSnapshot {
            printer_id: printer.clone(),
            state: PrinterState::Idle,
            local_settings: LocalSettings {
                allow_auto_approve: false,
            },
            job_id: None,
            telemetry: None,
        }],
    };
    refab_api::fleet::apply_snapshot(&mut tx, &account, &device, &snapshot)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("/v1/settings/printer/{printer}"),
            Some(&token),
            Some(json!({"set": {"identity.name": "Bench printer"}})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = h
        .call(
            Method::POST,
            "/v1/files",
            Some(&token),
            Some(json!({"kind": "gcode", "name": "part.gcode"})),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    account
}

async fn tenant(pool: &PgPool, account: &AccountId) -> sqlx::Transaction<'static, sqlx::Postgres> {
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT set_config('app.account_id', $1, true)")
        .bind(account.as_str())
        .execute(&mut *tx)
        .await
        .unwrap();
    tx
}

async fn count(
    pool: &PgPool,
    as_account: &AccountId,
    table: &str,
    owner_account: &AccountId,
) -> i64 {
    let mut tx = tenant(pool, as_account).await;
    let (n,): (i64,) = sqlx::query_as(AssertSqlSafe(format!(
        "SELECT count(*) FROM \"{table}\" WHERE account_id = $1"
    )))
    .bind(owner_account.as_str())
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    tx.rollback().await.unwrap();
    n
}

fn is_rls_or_privilege_error(e: &sqlx::Error) -> bool {
    e.as_database_error()
        .and_then(|d| d.code())
        .is_some_and(|c| c == "42501")
}

/// Two seeded accounts and every table, each with rows for both.
async fn two_accounts(h: &Harness) -> (AccountId, AccountId, Vec<String>) {
    let a = seeded_account(h, "rls_a").await;
    let b = seeded_account(h, "rls_b").await;
    let tables = common::public_tables(&h.owner).await;
    for t in &tables {
        assert!(
            count(h.app.db.pool(), &a, t, &a).await > 0,
            "fixture has no row in {t} for account A: extend seeded_account"
        );
        assert!(
            count(h.app.db.pool(), &b, t, &b).await > 0,
            "no row in {t} for B"
        );
    }
    (a, b, tables)
}

#[tokio::test]
async fn every_table_has_account_id() {
    let h = harness!();
    let tables = common::public_tables(&h.owner).await;
    for known in KNOWN_TABLES {
        assert!(tables.iter().any(|t| t == known), "missing table {known}");
    }
    for t in &tables {
        let col: Option<(String, String)> = sqlx::query_as(
            "SELECT data_type::text, is_nullable::text FROM information_schema.columns
             WHERE table_schema = 'public' AND table_name = $1 AND column_name = 'account_id'",
        )
        .bind(t)
        .fetch_optional(&h.owner)
        .await
        .unwrap();
        assert_eq!(
            col,
            Some(("text".into(), "NO".into())),
            "{t}.account_id must be text NOT NULL"
        );
        let (rls, force): (bool, bool) = sqlx::query_as(
            "SELECT relrowsecurity, relforcerowsecurity FROM pg_class
             WHERE oid = ('public.' || quote_ident($1))::regclass",
        )
        .bind(t)
        .fetch_one(&h.owner)
        .await
        .unwrap();
        assert!(
            rls && force,
            "{t}: row-level security must be enabled and forced"
        );
        let (tenant_policies,): (i64,) = sqlx::query_as(
            "SELECT count(*) FROM pg_policies WHERE schemaname = 'public' AND tablename = $1
             AND policyname = 'tenant' AND qual LIKE '%refab_account()%' AND with_check LIKE '%refab_account()%'",
        )
        .bind(t)
        .fetch_one(&h.owner)
        .await
        .unwrap();
        assert_eq!(tenant_policies, 1, "{t}: needs the tenant policy");
    }
    // No other schema holds tables, except the owner's migration bookkeeping.
    let (others,): (Vec<String>,) = sqlx::query_as(
        "SELECT coalesce(array_agg(n.nspname || '.' || c.relname), '{}')::text[] FROM pg_class c
         JOIN pg_namespace n ON n.oid = c.relnamespace
         WHERE c.relkind IN ('r', 'p') AND n.nspname NOT IN ('public', 'pg_catalog', 'information_schema')
           AND n.nspname NOT LIKE 'pg_toast%'",
    )
    .fetch_one(&h.owner)
    .await
    .unwrap();
    assert_eq!(others, vec!["refab_internal.schema_migrations".to_owned()]);
}

#[tokio::test]
async fn app_role_cannot_bypass_rls() {
    let h = harness!();
    let pool = h.app.db.pool();

    // Not a superuser, no BYPASSRLS, owns nothing (also checked at connect).
    refab_api::db::check_role(pool)
        .await
        .expect("the app role is safe");
    let (member_of_identity,): (bool,) =
        sqlx::query_as("SELECT pg_has_role(current_user, 'refab_identity', 'MEMBER')")
            .fetch_one(pool)
            .await
            .unwrap();
    assert!(
        !member_of_identity,
        "the app role must not be able to become refab_identity"
    );

    // Without a tenant, no table shows a row.
    seeded_account(&h, "bypass").await;
    for t in common::public_tables(&h.owner).await {
        let (n,): (i64,) = sqlx::query_as(AssertSqlSafe(format!("SELECT count(*) FROM \"{t}\"")))
            .fetch_one(pool)
            .await
            .unwrap();
        assert_eq!(n, 0, "{t} shows rows without a tenant");
    }

    for sql in [
        // Turning row security off makes the query fail, not see more.
        "SET LOCAL row_security = off; SELECT count(*) FROM accounts",
        "ALTER TABLE accounts DISABLE ROW LEVEL SECURITY",
        "ALTER TABLE accounts NO FORCE ROW LEVEL SECURITY",
        "DROP POLICY tenant ON accounts",
        "CREATE POLICY open ON accounts USING (true)",
        "SET LOCAL ROLE refab_identity",
        "CREATE TABLE public.escape (account_id text)",
        "SELECT * FROM refab_internal.schema_migrations",
        "GRANT refab_identity TO CURRENT_USER",
    ] {
        let mut tx = pool.begin().await.unwrap();
        let result = sqlx::raw_sql(AssertSqlSafe(sql)).execute(&mut *tx).await;
        assert!(result.is_err(), "the app role could run: {sql}");
        tx.rollback().await.unwrap();
    }
    let owner_name: (String,) = sqlx::query_as("SELECT current_user::text")
        .fetch_one(&h.owner)
        .await
        .unwrap();
    let mut tx = pool.begin().await.unwrap();
    let set_owner = sqlx::raw_sql(AssertSqlSafe(format!(
        "SET LOCAL ROLE \"{}\"",
        owner_name.0
    )))
    .execute(&mut *tx)
    .await;
    assert!(set_owner.is_err(), "the app role could become the owner");
}

#[tokio::test]
async fn app_refuses_owner_connection() {
    let Some((_, owner_url)) = common::db_urls() else {
        return;
    };
    let Some(_h) = Harness::new().await else {
        return;
    };
    let err = refab_api::db::Db::connect(&owner_url, 1).await.unwrap_err();
    assert!(
        matches!(err, refab_api::db::DbError::UnsafeRole(_)),
        "{err}"
    );
}

#[tokio::test]
async fn rls_blocks_cross_account_select() {
    let h = harness!();
    let (a, b, tables) = two_accounts(&h).await;
    let pool = h.app.db.pool();
    for t in &tables {
        assert_eq!(count(pool, &b, t, &a).await, 0, "B reads A's rows in {t}");
        let mut tx = tenant(pool, &b).await;
        let (foreign,): (i64,) = sqlx::query_as(AssertSqlSafe(format!(
            "SELECT count(*) FROM \"{t}\" WHERE account_id <> $1"
        )))
        .bind(b.as_str())
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        assert_eq!(foreign, 0, "B sees another account's rows in {t}");
        tx.rollback().await.unwrap();
    }
}

#[tokio::test]
async fn rls_blocks_cross_account_insert() {
    let h = harness!();
    let (a, b, tables) = two_accounts(&h).await;
    let pool = h.app.db.pool();
    for t in &tables {
        // One of A's rows, read as A.
        let mut tx = tenant(pool, &a).await;
        let (row,): (Value,) = sqlx::query_as(AssertSqlSafe(format!(
            "SELECT to_jsonb(r) FROM \"{t}\" r LIMIT 1"
        )))
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        tx.rollback().await.unwrap();

        // B writes a row that claims to be A's: refused by the policy.
        let mut tx = tenant(pool, &b).await;
        let err = sqlx::query(AssertSqlSafe(format!(
            "INSERT INTO \"{t}\" SELECT * FROM jsonb_populate_record(NULL::\"{t}\", $1)"
        )))
        .bind(&row)
        .execute(&mut *tx)
        .await
        .expect_err(&format!("B inserted a row for A into {t}"));
        assert!(is_rls_or_privilege_error(&err), "{t}: {err}");
        tx.rollback().await.unwrap();
    }

    // B cannot point its own rows at A's objects either (composite keys).
    let mut tx = tenant(pool, &a).await;
    let (a_device,): (String,) = sqlx::query_as("SELECT device_id FROM devices LIMIT 1")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    let mut tx = tenant(pool, &b).await;
    let err = sqlx::query(
        "INSERT INTO printers (account_id, printer_id, device_id, name, driver, connection)
         VALUES ($1, $2, $3, 'x', 'marlin_usb', '{}')",
    )
    .bind(b.as_str())
    .bind(refab_api::ids::printer().as_str())
    .bind(&a_device)
    .execute(&mut *tx)
    .await
    .expect_err("B attached a printer to A's bridge");
    assert_eq!(
        err.as_database_error().and_then(|d| d.code()).as_deref(),
        Some("23503"),
        "{err}"
    );
}

#[tokio::test]
async fn rls_blocks_cross_account_update() {
    let h = harness!();
    let (a, b, tables) = two_accounts(&h).await;
    let pool = h.app.db.pool();
    for t in &tables {
        let before = snapshot(pool, &a, t).await;
        let mut tx = tenant(pool, &b).await;
        match sqlx::query(AssertSqlSafe(format!(
            "UPDATE \"{t}\" SET account_id = account_id WHERE account_id = $1"
        )))
        .bind(a.as_str())
        .execute(&mut *tx)
        .await
        {
            Ok(r) => assert_eq!(r.rows_affected(), 0, "B updated A's rows in {t}"),
            Err(e) => assert!(is_rls_or_privilege_error(&e), "{t}: {e}"),
        }
        tx.rollback().await.unwrap();

        // B cannot move its own rows into A's account.
        let mut tx = tenant(pool, &b).await;
        let moved = sqlx::query(AssertSqlSafe(format!(
            "UPDATE \"{t}\" SET account_id = $1 WHERE account_id = $2"
        )))
        .bind(a.as_str())
        .bind(b.as_str())
        .execute(&mut *tx)
        .await;
        match moved {
            Ok(r) => panic!("B moved {} row(s) of {t} into A", r.rows_affected()),
            Err(e) => assert!(is_rls_or_privilege_error(&e), "{t}: {e}"),
        }
        tx.rollback().await.unwrap();
        assert_eq!(snapshot(pool, &a, t).await, before, "{t} changed for A");
    }
}

#[tokio::test]
async fn rls_blocks_cross_account_delete() {
    let h = harness!();
    let (a, b, tables) = two_accounts(&h).await;
    let pool = h.app.db.pool();
    for t in &tables {
        let before = snapshot(pool, &a, t).await;
        let mut tx = tenant(pool, &b).await;
        match sqlx::query(AssertSqlSafe(format!(
            "DELETE FROM \"{t}\" WHERE account_id = $1"
        )))
        .bind(a.as_str())
        .execute(&mut *tx)
        .await
        {
            Ok(r) => assert_eq!(r.rows_affected(), 0, "B deleted A's rows in {t}"),
            Err(e) => assert!(is_rls_or_privilege_error(&e), "{t}: {e}"),
        }
        tx.commit().await.ok();
        assert_eq!(snapshot(pool, &a, t).await, before, "{t} changed for A");
    }
}

/// A's rows in a table, as A sees them.
async fn snapshot(pool: &PgPool, a: &AccountId, t: &str) -> Vec<Value> {
    let mut tx = tenant(pool, a).await;
    let rows: Vec<(Value,)> = sqlx::query_as(AssertSqlSafe(format!(
        "SELECT to_jsonb(r) FROM \"{t}\" r ORDER BY 1::text"
    )))
    .fetch_all(&mut *tx)
    .await
    .unwrap();
    tx.rollback().await.unwrap();
    let mut v: Vec<Value> = rows.into_iter().map(|(r,)| r).collect();
    v.sort_by_key(|r| r.to_string());
    v
}
