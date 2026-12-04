//! Migration `0012_design_outputs` on a database an older server left
//! (P1-24; photos-to-cad spec, "Approval of a design version"): every
//! version's outputs are linked; an approval whose files are all present
//! and unchanged is carried over with every hash; one that cannot be
//! carried over is reset, never kept, and the project is read again at
//! the next start.

use std::path::PathBuf;

use serde_json::{Value, json};

use super::super::Db;
use crate::designs::machine::{Source, State, VersionState};
use crate::designs::store::{self, Actor, Approval, DesignData, VersionData, VersionFiles};

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn h(c: char) -> String {
    c.to_string().repeat(64)
}

fn design_data() -> Value {
    serde_json::to_value(DesignData {
        name: "Part".into(),
        source: Source::Description,
        description: None,
        model_file_id: None,
        state_reason: None,
        prior_state: None,
        answers: Default::default(),
        scale_bar_mm: None,
        scan: None,
        scan_cad_mesh: None,
        scan_tier: None,
        scan_pipeline: None,
        fell_back: false,
        run: None,
        created_by: Actor::system(),
    })
    .unwrap()
}

fn version_data(
    files: VersionFiles,
    pieces: Vec<Value>,
    run_id: &str,
    approved: Option<Approval>,
) -> Value {
    serde_json::to_value(VersionData {
        parent_version: None,
        change_kind: "document".into(),
        change_summary: "First".into(),
        document: json!({}),
        document_sha256: h('0'),
        document_file_id: "fil_doc".into(),
        files,
        renders: vec![],
        key_dimensions: vec![],
        bounding_box_mm: None,
        volume_mm3: None,
        target: None,
        fits_target: None,
        pieces,
        warnings: vec![],
        errors: vec![],
        approved,
        run_id: Some(run_id.to_owned()),
        created_by: Actor::system(),
    })
    .unwrap()
}

async fn exec(db: &Db, sql: &str, binds: &[&str]) {
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql.to_owned()));
    for b in binds {
        q = q.bind(*b);
    }
    q.execute(db.pool()).await.unwrap();
}

async fn file(db: &Db, id: &str, sha: &str) {
    exec(
        db,
        "INSERT INTO files (file_id, kind, name, size_bytes, sha256, created_by_kind, created_at)
         VALUES (?, 'mesh', 'part.stl', 1, ?, 'system', 1)",
        &[id, sha],
    )
    .await;
}

async fn project(db: &Db, id: &str) {
    exec(
        db,
        "INSERT INTO projects (project_id, name, status, manifest_sha256, designs, files, notes,
                               bytes_total, created_at, updated_at)
         VALUES (?, ?, 'active', ?, 1, 0, 0, 0, 1, 1)",
        &[id, id, &h('e')],
    )
    .await;
}

/// A split design `d` in project `p`, version 1 approved by the tray with
/// the STL's and piece 1's hashes recorded (an approval before 0012 never
/// recorded the plate's), built by run `run`, whose kept outputs give the
/// plate the hash `plate_built`.
async fn approved_split(
    db: &Db,
    p: &str,
    d: &str,
    run: &str,
    (stl, p1, plate): (&str, &str, &str),
    plate_built: &str,
) {
    project(db, p).await;
    let approval = Approval {
        by: "tray".into(),
        at: 5,
        hashes: [("stl", h('1')), ("piece_1", h('2'))]
            .into_iter()
            .map(|(k, v)| (k.to_owned(), json!(v)))
            .collect(),
    };
    let data = version_data(
        VersionFiles {
            stl: Some(stl.into()),
            plate: Some(plate.into()),
            ..Default::default()
        },
        vec![json!({"index": 1, "kind": "part", "file_id": p1,
                    "bounding_box_mm": null, "fits_target": true})],
        run,
        Some(approval),
    );
    exec(
        db,
        "INSERT INTO designs (design_id, project_id, state, data, created_at, updated_at)
         VALUES (?, ?, 'approved', ?, 1, 1)",
        &[d, p, &design_data().to_string()],
    )
    .await;
    for (seq, from, to, actor) in [
        ("1", None, "created", "agent"),
        ("2", Some("created"), "intake", "system"),
        ("3", Some("intake"), "modeling", "agent"),
        ("4", Some("modeling"), "review", "system"),
        ("5", Some("review"), "approved", "person"),
    ] {
        sqlx::query(
            "INSERT INTO design_transitions (design_id, seq, from_state, to_state, actor_kind, at)
             VALUES (?, ?, ?, ?, ?, 1)",
        )
        .bind(d)
        .bind(seq.parse::<i64>().unwrap())
        .bind(from)
        .bind(to)
        .bind(actor)
        .execute(db.pool())
        .await
        .unwrap();
    }
    let version_id = format!("dsv_{d}");
    exec(
        db,
        "INSERT INTO design_versions (version_id, design_id, version, state, data, created_at)
         VALUES (?, ?, 1, 'approved', ?, 1)",
        &[&version_id, d, &data.to_string()],
    )
    .await;
    exec(
        db,
        "INSERT INTO project_versions (version_id, project_id, design_id, version, state,
                                       stl_sha256, approved_by, approved_at)
         VALUES (?, ?, ?, 1, 'approved', ?, 'tray', 5)",
        &[&version_id, p, d, &h('1')],
    )
    .await;
    let result = json!({"outputs": [
        {"name": "stl", "file_id": stl, "media_type": "model/stl", "sha256": h('1'), "bytes": 1},
        {"name": "piece_1", "file_id": p1, "media_type": "model/stl", "sha256": h('2'), "bytes": 1},
        {"name": "plate", "file_id": plate, "media_type": "model/3mf", "sha256": plate_built, "bytes": 1},
    ], "data": {}, "warnings": []});
    exec(
        db,
        "INSERT INTO worker_runs (run_id, task, design_id, tier, input_hash, state, request, result, created_at)
         VALUES (?, 'cad.build', ?, 'cpu', ?, 'succeeded', '{}', ?, 1)",
        &[run, d, &h('9'), &result.to_string()],
    )
    .await;
}

async fn outputs(db: &Db, d: &str) -> Vec<(String, String, Option<String>, Option<String>)> {
    sqlx::query_as(
        "SELECT output, file_id, built_sha256, approved_sha256 FROM design_outputs
          WHERE design_id = ? ORDER BY output",
    )
    .bind(d)
    .fetch_all(db.pool())
    .await
    .unwrap()
}

async fn one<
    T: for<'r> sqlx::Decode<'r, sqlx::Sqlite> + sqlx::Type<sqlx::Sqlite> + Send + Unpin,
>(
    db: &Db,
    sql: &str,
    bind: &str,
) -> T {
    let (v,): (T,) = sqlx::query_as(sqlx::AssertSqlSafe(sql.to_owned()))
        .bind(bind)
        .fetch_one(db.pool())
        .await
        .unwrap();
    v
}

#[tokio::test]
async fn approvals_carried_over_only_with_every_output_unchanged() {
    let dir = Dir(std::env::temp_dir().join(format!("refab-0012-{}", crate::ids::ulid())));
    std::fs::create_dir_all(&dir.0).unwrap();
    let db = Db::open_through(&dir.0.join("refab.db"), 11).await.unwrap();

    // A: every file as approved and as built: carried over.
    approved_split(
        &db,
        "prj_A",
        "dsn_A",
        "wrk_A",
        ("fil_A_stl", "fil_A_p1", "fil_A_plate"),
        &h('3'),
    )
    .await;
    file(&db, "fil_A_stl", &h('1')).await;
    file(&db, "fil_A_p1", &h('2')).await;
    file(&db, "fil_A_plate", &h('3')).await;
    // B: the plate changed since its build (the approval never recorded
    // it): the version needs approval again.
    approved_split(
        &db,
        "prj_B",
        "dsn_B",
        "wrk_B",
        ("fil_B_stl", "fil_B_p1", "fil_B_plate"),
        &h('4'),
    )
    .await;
    file(&db, "fil_B_stl", &h('1')).await;
    file(&db, "fil_B_p1", &h('2')).await;
    file(&db, "fil_B_plate", &h('5')).await;
    // C: approved, but its build's run is no longer kept, so the plate's
    // build hash is unknown: reset too.
    approved_split(
        &db,
        "prj_C",
        "dsn_C",
        "wrk_C",
        ("fil_C_stl", "fil_C_p1", "fil_C_plate"),
        &h('6'),
    )
    .await;
    exec(&db, "DELETE FROM worker_runs WHERE run_id = 'wrk_C'", &[]).await;
    file(&db, "fil_C_stl", &h('1')).await;
    file(&db, "fil_C_p1", &h('2')).await;
    file(&db, "fil_C_plate", &h('6')).await;
    // An imported project: versions the design service does not hold.
    project(&db, "prj_I").await;
    exec(
        &db,
        "INSERT INTO project_versions (version_id, project_id, design_id, version, state)
         VALUES ('dsv_imported', 'prj_I', 'dsn_I', 1, 'built')",
        &[],
    )
    .await;

    // 0012 and every migration after it.
    let later: Vec<_> = super::MIGRATIONS
        .iter()
        .map(|m| m.version)
        .filter(|v| *v >= 12)
        .collect();
    assert_eq!(super::run(&db).await.unwrap(), later);

    // A: every output linked, every hash recorded, still approved.
    assert_eq!(
        outputs(&db, "dsn_A").await,
        vec![
            (
                "piece_1".into(),
                "fil_A_p1".into(),
                Some(h('2')),
                Some(h('2'))
            ),
            (
                "plate".into(),
                "fil_A_plate".into(),
                Some(h('3')),
                Some(h('3'))
            ),
            ("stl".into(), "fil_A_stl".into(), Some(h('1')), Some(h('1'))),
        ]
    );
    let state: String = one(
        &db,
        "SELECT state FROM design_versions WHERE design_id = ?",
        "dsn_A",
    )
    .await;
    assert_eq!(state, "approved");
    let state: String = one(
        &db,
        "SELECT state FROM designs WHERE design_id = ?",
        "dsn_A",
    )
    .await;
    assert_eq!(state, "approved");
    let manifest: String = one(
        &db,
        "SELECT manifest_sha256 FROM projects WHERE project_id = ?",
        "prj_A",
    )
    .await;
    assert_eq!(
        manifest,
        h('e'),
        "a project left as it was is not read again"
    );

    for (d, p, plate_built) in [
        ("dsn_B", "prj_B", Some(h('4'))),
        ("dsn_C", "prj_C", Some(h('6'))),
    ] {
        // Linked, nothing recorded as approved.
        let outs = outputs(&db, d).await;
        assert_eq!(outs.len(), 3, "{d}");
        assert!(outs.iter().all(|o| o.3.is_none()), "{d}: {outs:?}");
        assert_eq!(
            outs[1].2, plate_built,
            "{d}: the plate as built (or as recorded)"
        );
        // The version and the design, as the design service reads them.
        let mut tx = db.read().await.unwrap();
        let row = store::load(&mut tx, d).await.unwrap().unwrap();
        let versions = store::versions(&mut tx, d).await.unwrap();
        let transitions = store::transitions(&mut tx, d).await.unwrap();
        tx.rollback().await.unwrap();
        assert_eq!(versions[0].state, VersionState::Built, "{d}");
        assert_eq!(versions[0].v.approved, None, "{d}");
        assert_eq!(row.state, State::Review, "{d}");
        assert_eq!(row.d.state_reason.unwrap().code, "reapproval_needed");
        let last = transitions.last().unwrap();
        assert_eq!(
            (
                last.from.as_deref(),
                last.to.as_str(),
                last.actor_kind.as_str()
            ),
            (Some("approved"), "review", "system"),
            "{d}"
        );
        let pv: String = one(
            &db,
            "SELECT state FROM project_versions WHERE design_id = ?",
            d,
        )
        .await;
        assert_eq!(pv, "built", "{d}: the index no longer vouches for it");
        let manifest: String = one(
            &db,
            "SELECT manifest_sha256 FROM projects WHERE project_id = ?",
            p,
        )
        .await;
        assert_eq!(manifest, h('0'), "{p} is read again at the next start");
        let resets: i64 = one(
            &db,
            "SELECT count(*) FROM activity WHERE action = 'design.approval_reset' AND subject = ?",
            d,
        )
        .await;
        assert_eq!(resets, 1, "{d}");
        let changed: i64 = one(
            &db,
            "SELECT count(*) FROM activity WHERE action = 'design.state_changed' AND subject = ?",
            d,
        )
        .await;
        assert_eq!(changed, 1, "{d}");
    }
    let manifest: String = one(
        &db,
        "SELECT manifest_sha256 FROM projects WHERE project_id = ?",
        "prj_I",
    )
    .await;
    assert_eq!(
        manifest,
        h('0'),
        "an imported project is read again, to link its outputs"
    );
    db.close().await;
}
