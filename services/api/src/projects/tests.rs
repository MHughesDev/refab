//! Tests of saved projects (P1-13; projects spec, "Tests"; ADR-0033).
//!
//! The service against a real data folder and database; the import's
//! refusals against archives made here, one per rule; the routes through
//! the loopback listener with the tray's and an agent's credentials.

use std::io::{Cursor, Write};
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use bytes::Bytes;
use http_body_util::BodyExt;
use refab_protocol::{AgentId, Timestamp};
use serde_json::{Value, json};
use tower::ServiceExt;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use super::archive::Limits;
use super::manifest::{
    Actor, ActorKind, Approval, Design, DesignSource, FileEntry, FileFrom, FromKind, Version,
};
use super::*;
use crate::clock::FixedClock;
use crate::files::{FileKind, NewFile};
use crate::listen::testing::{self, TempDir, call};
use crate::principal::AgentKind;
use crate::secrets::MemorySecretStore;

const T0: i64 = 1_800_000_000;

// --- World -------------------------------------------------------------------

struct W {
    app: AppState,
    clock: Arc<FixedClock>,
    person: Person,
    assistant: Principal,
    _dir: TempDir,
}

async fn world() -> W {
    let dir = TempDir::new("projects");
    let clock = Arc::new(FixedClock::new(Timestamp::from_unix_seconds(T0).unwrap()));
    let app = testing::state(&dir, clock.clone(), Arc::new(MemorySecretStore::default())).await;
    let person = Person::new(PersonVia::Tray, app.install.person_id.clone());
    let mut tx = app.db.read().await.unwrap();
    let grants = crate::grants::list(&mut tx).await.unwrap();
    tx.rollback().await.unwrap();
    let assistant = Principal::Agent(
        grants
            .into_iter()
            .find(|g| g.agent_kind() == AgentKind::Assistant)
            .unwrap()
            .principal(),
    );
    W {
        app,
        clock,
        person,
        assistant,
        _dir: dir,
    }
}

impl W {
    fn tray(&self) -> Principal {
        Principal::Person(self.person.clone())
    }

    fn agent_id(&self) -> AgentId {
        match &self.assistant {
            Principal::Agent(a) => a.agent_id().clone(),
            Principal::Person(_) => unreachable!(),
        }
    }

    async fn upload(&self, kind: FileKind, name: &str, bytes: &[u8]) -> String {
        let req = NewFile {
            kind,
            name: name.into(),
            content_type: None,
        };
        crate::files::store(&self.app, &self.tray(), &req, Bytes::copy_from_slice(bytes))
            .await
            .unwrap()
            .file_id
    }

    async fn create(&self, name: &str, file_ids: Vec<String>, note: Option<&str>) -> Project {
        create(
            &self.app,
            &self.assistant,
            NewProject {
                name: name.into(),
                file_ids,
                note: note.map(str::to_owned),
            },
        )
        .await
        .unwrap()
    }

    fn dir(&self, id: &str) -> PathBuf {
        project_dir(&self.app, id)
    }

    async fn index_row(&self, id: &str) -> Option<index::Row> {
        let mut tx = self.app.db.read().await.unwrap();
        let row = index::get(&mut tx, id).await.unwrap();
        tx.rollback().await.unwrap();
        row
    }

    /// The whole index: every project row, every version row, and which
    /// project each file is in.
    async fn snapshot(&self) -> Value {
        let mut tx = self.app.db.read().await.unwrap();
        let rows = index::all(&mut tx).await.unwrap();
        let versions: Vec<VersionTuple> =
            sqlx::query_as("SELECT * FROM project_versions ORDER BY version_id")
                .fetch_all(&mut *tx)
                .await
                .unwrap();
        let files: Vec<(String, Option<String>, i64, String)> = sqlx::query_as(
            "SELECT file_id, project_id, size_bytes, sha256 FROM files ORDER BY file_id",
        )
        .fetch_all(&mut *tx)
        .await
        .unwrap();
        tx.rollback().await.unwrap();
        json!({
            "projects": rows.iter().map(|r| format!("{r:?}")).collect::<Vec<_>>(),
            "versions": versions.iter().map(|v| format!("{v:?}")).collect::<Vec<_>>(),
            "files": files.iter().map(|f| format!("{f:?}")).collect::<Vec<_>>(),
        })
    }

    async fn activity(&self) -> Vec<crate::activity::Record> {
        let mut tx = self.app.db.read().await.unwrap();
        let log = crate::activity::recent(&mut tx, 500).await.unwrap();
        tx.rollback().await.unwrap();
        log
    }

    /// A print job of `file_id` in `state`, written straight to the jobs
    /// table (the job service is not what is tested here).
    async fn job(&self, file_id: &str, state: &str) -> String {
        let job_id = ids::new_id("job");
        let printer = ids::new_id("prn");
        let mut tx = self.app.db.write().await.unwrap();
        let device = crate::fleet::create_device(&mut tx, "Workshop PC", None)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO printers (printer_id, device_id, name, driver, connection, created_at)
             VALUES (?, ?, 'Ender 3', 'marlin_usb', '{}', 0)",
        )
        .bind(&printer)
        .bind(device.as_str())
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO jobs (job_id, printer_id, file_id, name, state, gcode_sha256, facts,
                               queued_by_kind, created_at, updated_at)
             VALUES (?, ?, ?, 'Knob', ?, ?, '{}', 'person', ?, ?)",
        )
        .bind(&job_id)
        .bind(&printer)
        .bind(file_id)
        .bind(state)
        .bind("0".repeat(64))
        .bind(T0)
        .bind(T0)
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        job_id
    }

    async fn import(&self, archive: &[u8]) -> Result<Project, ServiceError> {
        self.import_with(archive, Limits::default()).await
    }

    async fn import_with(&self, archive: &[u8], limits: Limits) -> Result<Project, ServiceError> {
        let path = staging_file(&self.app).unwrap();
        std::fs::write(&path, archive).unwrap();
        import_with(&self.app, &self.person, ImportSource::Staged(path), limits).await
    }

    async fn export(&self, id: &str) -> Vec<u8> {
        let e = export(&self.app, &self.person, id).await.unwrap();
        std::fs::read(&e.path).unwrap()
    }
}

/// A `project_versions` row.
type VersionTuple = (
    String,
    String,
    String,
    i64,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<i64>,
);

/// A check's name and how it changes a good manifest.
type Mutation = (&'static str, Box<dyn Fn(&mut Value)>);

fn ts(s: i64) -> Timestamp {
    Timestamp::from_unix_seconds(s).unwrap()
}

/// A project as P1-09's design service will leave it, written by hand: one
/// design whose version 1 is approved, with its document, STL and 3MF, a
/// photo, and an agent's note.
fn designed(id: &str) -> (Manifest, Vec<(String, Vec<u8>)>) {
    let design = ids::new_id("dsn");
    let doc = br#"{"schema_version": 1, "units": "mm"}"#.to_vec();
    let stl = b"solid knob\nendsolid knob\n".to_vec();
    let threemf = b"3mf bytes of the knob".to_vec();
    let photo = vec![0xFFu8, 0xD8, 0xFF, 0xE0, 1, 2, 3, 4];
    let files = vec![
        (
            format!("cad/{design}/v1/design.json"),
            Role::Cad,
            doc,
            FromKind::DesignVersion,
        ),
        (
            format!("models/{design}/v1/part.stl"),
            Role::Model,
            stl,
            FromKind::DesignVersion,
        ),
        (
            format!("models/{design}/v1/part.3mf"),
            Role::Model,
            threemf,
            FromKind::DesignVersion,
        ),
        (
            format!("photos/{design}/0001.jpg"),
            Role::Photo,
            photo,
            FromKind::Capture,
        ),
    ];
    let mut m = Manifest::new(id.into(), "Amplifier knob".into(), ts(T0));
    m.designs.push(Design {
        design_id: design.clone(),
        name: "Control knob".into(),
        source: DesignSource::Photos,
        state: DesignState::Approved,
        versions: vec![Version {
            version: 1,
            version_id: ids::new_id("dsv"),
            state: VersionState::Approved,
            change_summary: "First version from the scan.".into(),
            document: files[0].0.clone(),
            created_by: Actor {
                kind: ActorKind::Agent,
                id: Some(ids::new_id("agt")),
            },
            created_at: ts(T0),
            approved: Some(Approval {
                by: "tray".into(),
                at: ts(T0 + 60),
            }),
        }],
    });
    for (path, role, bytes, kind) in &files {
        m.files.push(FileEntry {
            file_id: ids::new_id("fil"),
            role: *role,
            path: path.clone(),
            sha256: folder::sha256(bytes),
            bytes: bytes.len() as u64,
            media_type: "application/octet-stream".into(),
            created_by: Actor {
                kind: ActorKind::System,
                id: None,
            },
            created_at: ts(T0),
            from: FileFrom {
                kind: *kind,
                design_id: Some(design.clone()),
                version: (*kind == FromKind::DesignVersion).then_some(1),
                job_id: None,
            },
        });
    }
    m.notes.push(Note {
        note_id: ids::new_id("nte"),
        author: Author {
            kind: AuthorKind::Agent,
            id: ids::new_id("agt"),
            name: "Refab Assistant".into(),
        },
        text: "The shaft is a 6 mm D-shaft.".into(),
        imported: false,
        created_at: ts(T0),
        updated_at: ts(T0),
    });
    let bytes = files.into_iter().map(|(p, _, b, _)| (p, b)).collect();
    (m, bytes)
}

/// Write a project folder by hand (as a program on the PC could).
fn write_folder(dir: &Path, m: &Manifest, files: &[(String, Vec<u8>)]) {
    std::fs::create_dir_all(dir).unwrap();
    for (path, bytes) in files {
        let p = folder::join(dir, path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    }
    std::fs::write(dir.join("project.json"), m.to_bytes()).unwrap();
}

/// A ZIP of these entries (deflate), in order, with their names as given.
fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for (name, bytes) in entries {
        zip.start_file(*name, opts).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// The entries of a ZIP, in order.
fn entries_of(archive: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut zip = zip::ZipArchive::new(Cursor::new(archive.to_vec())).unwrap();
    (0..zip.len())
        .map(|i| {
            let mut e = zip.by_index(i).unwrap();
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut e, &mut bytes).unwrap();
            (e.name().unwrap().into_owned(), bytes)
        })
        .collect()
}

fn rezip(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
    let refs: Vec<(&str, &[u8])> = entries
        .iter()
        .map(|(n, b)| (n.as_str(), b.as_slice()))
        .collect();
    zip_of(&refs)
}

/// A small valid archive: an exported project with one STL.
async fn small_archive(w: &W) -> Vec<u8> {
    let f = w
        .upload(FileKind::Mesh, "bracket.stl", b"solid bracket")
        .await;
    let p = w
        .create("Bracket", vec![f], Some("PLA, 0.2 mm layers."))
        .await;
    w.export(&p.manifest.project_id).await
}

fn refused(r: Result<Project, ServiceError>) -> String {
    match r {
        Err(ServiceError::Conflict { code, message }) => {
            assert_eq!(code, "bad_project", "{message}");
            message
        }
        other => panic!("expected bad_project, got {other:?}"),
    }
}

/// Nothing was stored: no new project row, no folder but the staging one.
async fn nothing_stored(w: &W, before: usize) {
    let mut tx = w.app.db.read().await.unwrap();
    let n = index::all(&mut tx).await.unwrap().len();
    tx.rollback().await.unwrap();
    assert_eq!(n, before, "no project was stored");
    let folders = std::fs::read_dir(root(&w.app))
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .file_name()
                .to_str()
                .is_some_and(|n| n.starts_with("prj_"))
        })
        .count();
    assert_eq!(folders, before, "no project folder was made");
    let staging = root(&w.app).join(folder::STAGING);
    let left = std::fs::read_dir(staging).map_or(0, |d| d.count());
    assert_eq!(left, 0, "the staging folder is empty again");
}

// --- The manifest ------------------------------------------------------------

/// The spec's example manifest matches the schema (projects spec, "Tests").
#[test]
fn manifest_example_matches_schema() {
    let spec = include_str!("../../../../docs/specs/projects.md").replace("\r\n", "\n");
    let example = spec
        .split("### Example")
        .nth(1)
        .and_then(|s| s.split("```json\n").nth(1))
        .and_then(|s| s.split("\n```").next())
        .unwrap();
    // The schema: every field, its type and pattern (serde's types refuse
    // what the schema refuses).
    let value = manifest::strict_json(example.as_bytes()).unwrap();
    let mut m: Manifest = serde_json::from_value(value).unwrap();
    assert_eq!(m.project_id, "prj_01JEZ3Q6V8C0000000000000P1");
    assert_eq!(m.notes.len(), 2);
    // The example lists only some of its files (not the design document a
    // version names), so the whole-project checks need that file added.
    assert_eq!(
        manifest::validate(&m).unwrap_err(),
        "a version's document is not one of the project's files"
    );
    let mut doc = m.files[0].clone();
    doc.file_id = ids::new_id("fil");
    doc.role = Role::Cad;
    doc.path = m.designs[0].versions[0].document.clone();
    m.files.push(doc);
    manifest::validate(&m).unwrap();
    // And what the server writes reads back the same.
    assert_eq!(manifest::parse(&m.to_bytes()).unwrap(), m);
}

#[test]
fn manifest_schema_refusals() {
    let (m, _) = designed(&ids::new_id("prj"));
    let good: Value = serde_json::from_slice(&m.to_bytes()).unwrap();
    let cases: Vec<Mutation> = vec![
        ("an extra field", Box::new(|v| v["surprise"] = json!(1))),
        (
            "a missing field",
            Box::new(|v| {
                v.as_object_mut().unwrap().remove("imported_from");
            }),
        ),
        ("schema 2", Box::new(|v| v["schema_version"] = json!(2))),
        (
            "a bad project ID",
            Box::new(|v| v["project_id"] = json!("prj_x")),
        ),
        ("an empty name", Box::new(|v| v["name"] = json!(""))),
        (
            "a long name",
            Box::new(|v| v["name"] = json!("x".repeat(65))),
        ),
        (
            "a bad time",
            Box::new(|v| v["created_at"] = json!("yesterday")),
        ),
        (
            "a bad role",
            Box::new(|v| v["files"][0]["role"] = json!("secret")),
        ),
        (
            "a role in the wrong folder",
            Box::new(|v| v["files"][0]["role"] = json!("model")),
        ),
        (
            "an upper-case hash",
            Box::new(|v| v["files"][0]["sha256"] = json!("A".repeat(64))),
        ),
        (
            "a negative size",
            Box::new(|v| v["files"][0]["bytes"] = json!(-1)),
        ),
        (
            "a path with ..",
            Box::new(|v| v["files"][0]["path"] = json!("cad/../x")),
        ),
        (
            "a duplicate path",
            Box::new(|v| {
                let p = v["files"][0]["path"].clone();
                v["files"][1]["path"] = p;
            }),
        ),
        (
            "a duplicate file ID",
            Box::new(|v| {
                let id = v["files"][0]["file_id"].clone();
                v["files"][1]["file_id"] = id;
            }),
        ),
        (
            "a document not in the files",
            Box::new(|v| {
                v["designs"][0]["versions"][0]["document"] = json!("cad/other/design.json");
            }),
        ),
        (
            "version 0",
            Box::new(|v| v["designs"][0]["versions"][0]["version"] = json!(0)),
        ),
        (
            "an empty note",
            Box::new(|v| v["notes"][0]["text"] = json!("")),
        ),
        (
            "a note kind system",
            Box::new(|v| v["notes"][0]["author"]["kind"] = json!("system")),
        ),
        (
            "501 notes",
            Box::new(|v| {
                let n = v["notes"][0].clone();
                let mut notes = Vec::new();
                for _ in 0..501 {
                    let mut n = n.clone();
                    n["note_id"] = json!(ids::new_id("nte"));
                    notes.push(n);
                }
                v["notes"] = json!(notes);
            }),
        ),
    ];
    for (what, change) in cases {
        let mut v = good.clone();
        change(&mut v);
        let r = manifest::parse(&serde_json::to_vec(&v).unwrap());
        assert!(r.is_err(), "{what} was accepted");
    }
    assert!(manifest::parse(&serde_json::to_vec(&good).unwrap()).is_ok());
    // A key twice in one object.
    let text = String::from_utf8(m.to_bytes()).unwrap();
    let twice = text.replacen("\"name\":", "\"name\": \"A\", \"name\":", 1);
    let err = manifest::parse(twice.as_bytes()).unwrap_err();
    assert!(err.contains("not valid JSON"), "{err}");
    assert!(manifest::parse(b"[]").is_err());
    assert!(manifest::parse(&[0xFF, 0xFE]).is_err());
}

/// Every role's path; a name with `..`, a drive, a reserved name or an odd
/// character is cleaned (projects spec, "Tests").
#[test]
fn names_are_cleaned_and_paths_checked() {
    for role in Role::ALL {
        let path = format!("{}/x.bin", role.folder());
        assert_eq!(manifest::check_path(&path).unwrap(), role);
    }
    for (raw, clean) in [
        ("bracket.stl", "bracket.stl"),
        ("My Bracket (v2).stl", "My_Bracket__v2_.stl"),
        ("../../etc/passwd", "_._.._etc_passwd"),
        ("C:\\Windows\\win.ini", "C__Windows_win.ini"),
        ("CON", "_CON"),
        ("nul.txt", "_nul.txt"),
        ("com1", "_com1"),
        (".hidden", "_hidden"),
        ("trailing.", "trailing_"),
        ("", "file"),
        ("été.stl", "_t_.stl"),
    ] {
        let got = manifest::clean_name(raw);
        assert_eq!(got, clean, "{raw}");
        assert!(
            manifest::check_path(&format!("files/{got}")).is_ok(),
            "{raw}"
        );
    }
    assert_eq!(manifest::clean_name(&"a".repeat(300)).len(), 100);
    let mut taken = HashSet::new();
    assert_eq!(
        manifest::unique_path("models", "part.stl", &mut taken),
        "models/part.stl"
    );
    assert_eq!(
        manifest::unique_path("models", "PART.stl", &mut taken),
        "models/PART-2.stl"
    );
    assert_eq!(
        manifest::unique_path("models", "part.stl", &mut taken),
        "models/part-3.stl"
    );
    for bad in [
        "../x",
        "files/../x",
        "files/./x",
        "/etc/passwd",
        "files//x",
        "C:/x",
        "files/C:x",
        "files\\x",
        "files/a\\b",
        "files/CON",
        "files/aux.txt",
        "files/x.",
        "files/.x",
        "files",
        "files/",
        "elsewhere/x",
        "",
    ] {
        assert!(manifest::check_path(bad).is_err(), "{bad} was accepted");
    }
}

// --- The folder and the index ----------------------------------------------------

/// The folder holds the manifest the server returned, each file at its path
/// with its bytes, and the index holds the manifest's hash (projects spec,
/// "The project folder", "The manifest").
#[tokio::test]
async fn project_folder_matches_manifest() {
    let w = world().await;
    let stl = w
        .upload(FileKind::Mesh, "My Bracket.stl", b"solid bracket")
        .await;
    let gcode = w
        .upload(FileKind::Gcode, "bracket.gcode", b"G28\nG1 X10\n")
        .await;
    let photo = w.upload(FileKind::Photo, "desk.jpg", b"jpeg").await;
    let p = w
        .create(
            "Desk bracket",
            vec![stl.clone(), gcode.clone(), photo.clone()],
            Some("Fits a 25 mm desk edge."),
        )
        .await;
    let id = &p.manifest.project_id;
    let dir = w.dir(id);

    let on_disk = manifest::parse(&std::fs::read(dir.join("project.json")).unwrap()).unwrap();
    assert_eq!(on_disk, p.manifest);
    let paths: Vec<(&str, Role)> = on_disk
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.role))
        .collect();
    assert_eq!(
        paths,
        vec![
            ("models/My_Bracket.stl", Role::Model),
            ("gcode/bracket.gcode", Role::Gcode),
            ("files/desk.jpg", Role::File),
        ]
    );
    for f in &on_disk.files {
        let bytes = std::fs::read(folder::join(&dir, &f.path)).unwrap();
        assert_eq!(folder::sha256(&bytes), f.sha256);
        assert_eq!(bytes.len() as u64, f.bytes);
        // The files store still serves it by its ID.
        let (_, served) = crate::files::content(&w.app, &w.tray(), &f.file_id)
            .await
            .unwrap();
        assert_eq!(served.as_ref(), bytes.as_slice());
    }
    assert!(!dir.join("project.json.tmp").exists());

    // The index is the manifest's view of it.
    let row = w.index_row(id).await.unwrap();
    let manifest_bytes = std::fs::read(dir.join("project.json")).unwrap();
    assert_eq!(row.manifest_sha256, folder::sha256(&manifest_bytes));
    assert_eq!((row.files, row.notes, row.designs), (3, 1, 0));
    assert_eq!(row.bytes_total as u64, p.bytes_total);
    assert_eq!(
        p.bytes_total,
        manifest_bytes.len() as u64 + 13 + 11 + 4,
        "the manifest and every file"
    );
    let mut tx = w.app.db.read().await.unwrap();
    for f in [&stl, &gcode, &photo] {
        assert_eq!(
            index::file(&mut tx, f)
                .await
                .unwrap()
                .unwrap()
                .project_id
                .as_deref(),
            Some(id.as_str())
        );
    }
    tx.rollback().await.unwrap();

    // Every change rewrites the manifest, then the index, which agree.
    add_note(&w.app, &w.tray(), id, "Printed in PETG.".into())
        .await
        .unwrap();
    let bytes = std::fs::read(dir.join("project.json")).unwrap();
    assert_eq!(
        w.index_row(id).await.unwrap().manifest_sha256,
        folder::sha256(&bytes)
    );
    assert_eq!(manifest::parse(&bytes).unwrap().notes.len(), 2);

    // A file already in a project cannot go into another; an unknown or
    // malformed one is not found.
    let again = create(
        &w.app,
        &w.assistant,
        NewProject {
            name: "Again".into(),
            file_ids: vec![stl.clone()],
            note: None,
        },
    )
    .await;
    assert!(
        matches!(again, Err(ServiceError::BadRequest(_))),
        "{again:?}"
    );
    for missing in [ids::new_id("fil"), "fil_../../x".to_owned()] {
        let r = create(
            &w.app,
            &w.assistant,
            NewProject {
                name: "Missing".into(),
                file_ids: vec![missing],
                note: None,
            },
        )
        .await;
        assert!(matches!(r, Err(ServiceError::NotFound("file"))), "{r:?}");
    }
    let log = w.activity().await;
    assert!(
        log.iter()
            .any(|e| e.action == "project.created" && e.actor_kind == "agent")
    );
}

/// The index rebuilt from the folders equals the one before; a manifest
/// changed outside the server is re-read; a folder gone leaves the index
/// (projects spec, "Tests").
#[tokio::test]
async fn index_rebuilds_from_folders() {
    let w = world().await;
    let a = w.upload(FileKind::Mesh, "a.stl", b"solid a").await;
    let b = w.upload(FileKind::Gcode, "b.gcode", b"G28").await;
    let p1 = w.create("One", vec![a], Some("First.")).await;
    w.clock.advance(10);
    let p2 = w.create("Two", vec![b], None).await;
    // And one made by P1-09's design service, with an approved version.
    let p3 = ids::new_id("prj");
    let (m3, files3) = designed(&p3);
    write_folder(&w.dir(&p3), &m3, &files3);
    let first = rebuild(&w.app).await.unwrap();
    assert_eq!((first.unchanged, first.reread, first.removed), (2, 1, 0));
    assert!(first.needs_attention.is_empty(), "{first:?}");
    let before = w.snapshot().await;

    // Lose the index entirely: the rebuild reads every folder again.
    sqlx::query("DELETE FROM projects")
        .execute(w.app.db.pool())
        .await
        .unwrap();
    sqlx::query("UPDATE files SET project_id = NULL")
        .execute(w.app.db.pool())
        .await
        .unwrap();
    let r = rebuild(&w.app).await.unwrap();
    assert_eq!((r.unchanged, r.reread, r.removed), (0, 3, 0), "{r:?}");
    assert_eq!(
        w.snapshot().await,
        before,
        "the rebuilt index equals the one before"
    );

    // Nothing changed: every folder is taken as it is.
    let r = rebuild(&w.app).await.unwrap();
    assert_eq!((r.unchanged, r.reread), (3, 0));
    assert_eq!(w.snapshot().await, before);

    // A folder whose files do not match its manifest is skipped and listed.
    let p2_dir = w.dir(&p2.manifest.project_id);
    std::fs::write(p2_dir.join("gcode/b.gcode"), b"G29").unwrap();
    let mut m2 = p2.manifest.clone();
    m2.name = "Two, renamed outside".into();
    std::fs::write(p2_dir.join("project.json"), m2.to_bytes()).unwrap();
    let r = rebuild(&w.app).await.unwrap();
    assert_eq!(r.needs_attention.len(), 1, "{r:?}");
    assert_eq!(r.needs_attention[0].folder, p2.manifest.project_id);
    assert!(r.needs_attention[0].problem.contains("SHA-256"), "{r:?}");
    // It keeps its row, as last read, and the list marks it (G-06).
    let kept = w.index_row(&p2.manifest.project_id).await.unwrap();
    assert_eq!(kept.name, "Two");
    let listed = list(&w.app, &w.tray(), ListProjects::default())
        .await
        .unwrap();
    assert_eq!(listed.len(), 3);
    let two = listed
        .iter()
        .find(|s| s.project_id == p2.manifest.project_id)
        .unwrap();
    assert!(two.needs_attention.is_some(), "{two:?}");

    // A folder gone is dropped from the index.
    std::fs::remove_dir_all(w.dir(&p1.manifest.project_id)).unwrap();
    let r = rebuild(&w.app).await.unwrap();
    assert_eq!(r.removed, 1, "{r:?}");
    assert!(w.index_row(&p1.manifest.project_id).await.is_none());
}

/// A project whose folder no longer passes its checks is listed with
/// `needs_attention: {problem}`, after the rebuild and after a read alike;
/// the others with `null`. Put back, the next rebuild or read clears it
/// (projects spec, "Needs attention"; G-06).
#[tokio::test]
async fn projects_list_marks_needs_attention() {
    let w = world().await;
    let a = w.upload(FileKind::Mesh, "a.stl", b"solid a").await;
    let b = w.upload(FileKind::Gcode, "b.gcode", b"G28").await;
    let one = w.create("One", vec![a], None).await;
    let two = w.create("Two", vec![b], None).await;
    let (one_id, two_id) = (&one.manifest.project_id, &two.manifest.project_id);
    let marks = |list: &[Summary]| -> Vec<(String, Option<String>)> {
        let mut v: Vec<_> = list
            .iter()
            .map(|s| {
                (
                    s.name.clone(),
                    s.needs_attention.as_ref().map(|a| a.problem.clone()),
                )
            })
            .collect();
        v.sort();
        v
    };
    let all = || ListProjects {
        status: Some("all".into()),
        limit: None,
    };
    let listed = list(&w.app, &w.tray(), all()).await.unwrap();
    assert_eq!(
        marks(&listed),
        vec![("One".into(), None), ("Two".into(), None)]
    );
    let v = serde_json::to_value(&listed[0]).unwrap();
    assert_eq!(v["needs_attention"], Value::Null, "{v}");

    // Two's manifest and a file of it changed outside Refab (the name, by
    // hand; the G-code, by another program): the rebuild marks it.
    let gcode = w.dir(two_id).join("gcode/b.gcode");
    let two_manifest = w.dir(two_id).join("project.json");
    let two_good = std::fs::read(&two_manifest).unwrap();
    let mut edited = two.manifest.clone();
    edited.name = "Two, renamed outside".into();
    std::fs::write(&two_manifest, edited.to_bytes()).unwrap();
    std::fs::write(&gcode, b"G29").unwrap();
    let r = rebuild(&w.app).await.unwrap();
    assert_eq!(r.needs_attention.len(), 1, "{r:?}");
    let listed = list(&w.app, &w.tray(), all()).await.unwrap();
    let problem = "a file's SHA-256 differs from the manifest's".to_owned();
    assert_eq!(
        marks(&listed),
        vec![("One".into(), None), ("Two".into(), Some(problem.clone()))]
    );
    let v = serde_json::to_value(listed.iter().find(|s| &s.project_id == two_id).unwrap()).unwrap();
    assert_eq!(v["needs_attention"], json!({"problem": problem}));
    // An agent with `view` sees the same mark (list_projects).
    let listed = list(&w.app, &w.assistant, all()).await.unwrap();
    assert_eq!(marks(&listed)[1].1.as_deref(), Some(problem.as_str()));

    // Put back: the next rebuild clears it.
    std::fs::write(&gcode, b"G28").unwrap();
    std::fs::write(&two_manifest, &two_good).unwrap();
    let r = rebuild(&w.app).await.unwrap();
    assert!(r.needs_attention.is_empty(), "{r:?}");
    let listed = list(&w.app, &w.tray(), all()).await.unwrap();
    assert_eq!(
        marks(&listed),
        vec![("One".into(), None), ("Two".into(), None)]
    );

    // A manifest changed outside Refab, found by reading the project (no
    // rebuild): the read is refused and the list marks it.
    let manifest_path = w.dir(one_id).join("project.json");
    let good = std::fs::read(&manifest_path).unwrap();
    std::fs::write(&manifest_path, b"{ not json").unwrap();
    let e = get(&w.app, &w.tray(), one_id).await.unwrap_err();
    assert_eq!(e.code(), "project_needs_attention");
    let listed = list(&w.app, &w.tray(), all()).await.unwrap();
    let one_mark = marks(&listed)[0].1.clone().unwrap();
    assert!(one_mark.starts_with("project.json is "), "{one_mark}");
    // It is still listed among the active projects.
    assert_eq!(
        list(&w.app, &w.tray(), ListProjects::default())
            .await
            .unwrap()
            .len(),
        2
    );

    // Put back, the next read passes and clears it.
    std::fs::write(&manifest_path, &good).unwrap();
    get(&w.app, &w.tray(), one_id).await.unwrap();
    let listed = list(&w.app, &w.tray(), all()).await.unwrap();
    assert_eq!(
        marks(&listed),
        vec![("One".into(), None), ("Two".into(), None)]
    );

    // A folder gone takes its mark with it.
    std::fs::write(&manifest_path, b"{ not json").unwrap();
    assert!(get(&w.app, &w.tray(), one_id).await.is_err());
    std::fs::remove_dir_all(w.dir(one_id)).unwrap();
    let r = rebuild(&w.app).await.unwrap();
    assert_eq!(r.removed, 1, "{r:?}");
    assert!(attention_of(&w.app, one_id).is_none());
}

/// Reading a project that needs attention answers `409
/// project_needs_attention` with the project's ID, its name and the
/// problem, through the route as through the service; once the folder
/// passes, `200`. A person can still delete it (projects spec, "Needs
/// attention"; G-06).
#[tokio::test]
async fn project_read_marks_needs_attention() {
    let w = testing::World::new().await;
    let tray = w.tray().to_owned();
    let (_, viewer) = w.grant(json!(["view"])).await;
    let person = Principal::Person(Person::new(
        PersonVia::Tray,
        w.app.install.person_id.clone(),
    ));
    let p = create(
        &w.app,
        &person,
        NewProject {
            name: "Knob".into(),
            file_ids: Vec::new(),
            note: Some("A 6 mm D-shaft.".into()),
        },
    )
    .await
    .unwrap();
    let id = p.manifest.project_id.clone();
    let path = format!("/v1/projects/{id}");
    let (status, res) = call(&w.loopback, Method::GET, &path, Some(&viewer), None).await;
    assert_eq!(status, StatusCode::OK, "{res}");

    // The manifest's note edited by hand into something the schema refuses.
    let manifest_path = project_dir(&w.app, &id).join("project.json");
    let good = std::fs::read(&manifest_path).unwrap();
    let mut edited: Value = serde_json::from_slice(&good).unwrap();
    edited["notes"][0]["text"] = json!("");
    std::fs::write(&manifest_path, serde_json::to_vec(&edited).unwrap()).unwrap();

    let mut problems = Vec::new();
    for token in [&viewer, &tray] {
        let (status, res) = call(&w.loopback, Method::GET, &path, Some(token), None).await;
        assert_eq!(status, StatusCode::CONFLICT, "{res}");
        let e = &res["error"];
        assert_eq!(e["code"], "project_needs_attention", "{res}");
        assert_eq!(e["detail"]["project_id"], json!(id), "{res}");
        assert_eq!(e["detail"]["name"], "Knob", "{res}");
        let problem = e["detail"]["needs_attention"]["problem"].as_str().unwrap();
        assert!(problem.contains("note"), "{problem}");
        assert!(!problem.contains(&*w.app.files.dir().to_string_lossy()));
        problems.push(problem.to_owned());
    }
    // The list says the same.
    let (status, res) = call(
        &w.loopback,
        Method::GET,
        "/v1/projects?status=all",
        Some(&viewer),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(
        res["projects"][0]["needs_attention"],
        json!({"problem": problems[0]}),
        "{res}"
    );
    // Changing it reads it first, and is refused the same way.
    let (status, res) = call(
        &w.loopback,
        Method::PATCH,
        &path,
        Some(&tray),
        Some(json!({"name": "Knob 2"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{res}");
    assert_eq!(res["error"]["code"], "project_needs_attention");

    // Put back: the read passes again, and the list's mark is gone.
    std::fs::write(&manifest_path, &good).unwrap();
    let (status, res) = call(&w.loopback, Method::GET, &path, Some(&viewer), None).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(res["project"]["name"], "Knob");
    let (_, res) = call(
        &w.loopback,
        Method::GET,
        "/v1/projects",
        Some(&viewer),
        None,
    )
    .await;
    assert_eq!(res["projects"][0]["needs_attention"], Value::Null, "{res}");

    // Broken again: a person can still delete it.
    std::fs::write(&manifest_path, b"[]").unwrap();
    let (status, _) = call(&w.loopback, Method::GET, &path, Some(&viewer), None).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, res) = call(&w.loopback, Method::DELETE, &path, Some(&tray), None).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    let (status, _) = call(&w.loopback, Method::GET, &path, Some(&viewer), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(attention_of(&w.app, &id).is_none());
}

/// Editing `project.json` on the PC can never approve a design: a version
/// marked approved in it comes back `built`, unless the index already held
/// it approved with the same STL and 3MF hashes (projects spec, "The
/// manifest"; safety policy, "Designs (P1)").
#[tokio::test]
async fn manifest_edited_outside_never_approves() {
    let w = world().await;
    let id = ids::new_id("prj");
    let (m, files) = designed(&id);
    let dir = w.dir(&id);
    write_folder(&dir, &m, &files);
    rebuild(&w.app).await.unwrap();
    let got = get(&w.app, &w.tray(), &id).await.unwrap().manifest;
    let v = &got.designs[0].versions[0];
    assert_eq!(v.state, VersionState::Built);
    assert_eq!(v.approved, None);
    assert_eq!(got.designs[0].state, DesignState::Review);
    // The folder now says so too.
    let on_disk = manifest::parse(&std::fs::read(dir.join("project.json")).unwrap()).unwrap();
    assert_eq!(on_disk.designs[0].versions[0].state, VersionState::Built);
    let log = w.activity().await;
    let reread = log.iter().find(|e| e.action == "project.reread").unwrap();
    assert_eq!(reread.detail["approvals_dropped"], json!(1));

    // As if a person approved it through the server (P1-09): the index
    // holds the approval with the export hashes.
    let (stl, threemf) = m.export_hashes(&m.designs[0].design_id, 1);
    sqlx::query(
        "UPDATE project_versions SET state = 'approved', approved_by = 'phone:pho_x', approved_at = ?
          WHERE version_id = ?",
    )
    .bind(T0 + 100)
    .bind(&m.designs[0].versions[0].version_id)
    .execute(w.app.db.pool())
    .await
    .unwrap();
    // ... and the hash of every design output it recorded (P1-24).
    sqlx::query("UPDATE design_outputs SET approved_sha256 = built_sha256 WHERE version_id = ?")
        .bind(&m.designs[0].versions[0].version_id)
        .execute(w.app.db.pool())
        .await
        .unwrap();
    // The manifest, edited outside again (approved, with another approver):
    // the index vouches for the approval, so it stays, as the index has it.
    let mut edited = m.clone();
    edited.name = "Knob".into();
    std::fs::write(dir.join("project.json"), edited.to_bytes()).unwrap();
    let got = get(&w.app, &w.tray(), &id).await.unwrap().manifest;
    let v = &got.designs[0].versions[0];
    assert_eq!(v.state, VersionState::Approved);
    assert_eq!(
        v.approved.as_ref().unwrap().by,
        "phone:pho_x",
        "the index's approver"
    );
    assert!(stl.is_some() && threemf.is_some());

    // The STL changed outside (bytes and the manifest's hash): the approval
    // was for other bytes, so it is dropped.
    let stl_path = edited.files[1].path.clone();
    let new_stl = b"solid other\nendsolid other\n".to_vec();
    std::fs::write(folder::join(&dir, &stl_path), &new_stl).unwrap();
    let mut changed = edited.clone();
    changed.files[1].sha256 = folder::sha256(&new_stl);
    changed.files[1].bytes = new_stl.len() as u64;
    changed.name = "Knob 2".into();
    std::fs::write(dir.join("project.json"), changed.to_bytes()).unwrap();
    let got = get(&w.app, &w.tray(), &id).await.unwrap().manifest;
    assert_eq!(got.designs[0].versions[0].state, VersionState::Built);
    assert_eq!(got.designs[0].versions[0].approved, None);
}

// --- Notes -----------------------------------------------------------------------

/// A note records its author (an agent by its grant and name, a person by
/// the tray or the phone) and its times; the text is never logged; an agent
/// adds, a person adds, edits and deletes (projects spec, "Notes").
#[tokio::test]
async fn notes_record_author_and_time() {
    let w = world().await;
    let p = w.create("Knob", vec![], None).await;
    let id = p.manifest.project_id.clone();

    w.clock.advance(60);
    let by_agent = add_note(
        &w.app,
        &w.assistant,
        &id,
        "The shaft is a 6 mm D-shaft.".into(),
    )
    .await
    .unwrap();
    assert_eq!(by_agent.author.kind, AuthorKind::Agent);
    assert_eq!(by_agent.author.id, w.agent_id().to_string());
    assert_eq!(by_agent.author.name, "Refab Assistant");
    assert_eq!(by_agent.created_at, ts(T0 + 60));
    assert_eq!(by_agent.updated_at, ts(T0 + 60));
    assert!(!by_agent.imported);
    assert!(NoteId::parse(&by_agent.note_id).is_some());

    w.clock.advance(60);
    let by_tray = add_note(
        &w.app,
        &w.tray(),
        &id,
        "Printed in PETG: tight by 0.2 mm.".into(),
    )
    .await
    .unwrap();
    assert_eq!(by_tray.author.kind, AuthorKind::Person);
    assert_eq!(by_tray.author.id, "tray");
    assert_eq!(by_tray.created_at, ts(T0 + 120));

    // A paired phone by its name.
    let phones = crate::pairing::Phones::new(
        w.app.secrets.clone(),
        w.app.clock.clone(),
        Arc::new(crate::listen::conns::Connections::default()),
    );
    let (phone, _) = phones.add("Pixel 8").await.unwrap();
    let on_phone = Principal::Person(Person::new(
        PersonVia::Phone(phone.phone_id.clone()),
        w.app.install.person_id.clone(),
    ));
    let by_phone = add_note(&w.app, &on_phone, &id, "Use 4 perimeters.".into())
        .await
        .unwrap();
    assert_eq!(by_phone.author.id, format!("phone:{}", phone.phone_id));
    assert_eq!(by_phone.author.name, "Pixel 8");

    // A person edits the agent's note: the author stays, the time moves.
    w.clock.advance(60);
    let edited = edit_note(
        &w.app,
        &w.person,
        &id,
        &by_agent.note_id,
        "A 6 mm D-shaft, flat 4.5 mm.".into(),
    )
    .await
    .unwrap();
    assert_eq!(edited.author, by_agent.author);
    assert_eq!(edited.created_at, ts(T0 + 60));
    assert_eq!(edited.updated_at, ts(T0 + 180));
    delete_note(&w.app, &w.person, &id, &by_tray.note_id)
        .await
        .unwrap();

    // get_project's view: every note, newest first.
    let got = get(&w.app, &w.assistant, &id).await.unwrap();
    let brief = Brief::from(&got);
    let order: Vec<&str> = brief.notes.iter().map(|n| n.note_id.as_str()).collect();
    assert_eq!(
        order,
        vec![by_phone.note_id.as_str(), by_agent.note_id.as_str()]
    );

    // Limits.
    let empty = add_note(&w.app, &w.assistant, &id, "   ".into()).await;
    assert!(matches!(empty, Err(ServiceError::BadRequest(_))));
    let long = add_note(&w.app, &w.assistant, &id, "x".repeat(1001)).await;
    assert!(matches!(long, Err(ServiceError::BadRequest(_))));

    // The log names the actor and the note, never the text.
    let log = w.activity().await;
    let text = serde_json::to_string(&log).unwrap();
    for t in ["D-shaft", "PETG", "perimeters"] {
        assert!(!text.contains(t), "{t} was logged");
    }
    for action in [
        "project.note_added",
        "project.note_edited",
        "project.note_deleted",
    ] {
        assert!(log.iter().any(|e| e.action == action), "{action}");
    }
    let added = log
        .iter()
        .find(|e| e.action == "project.note_added" && e.actor_kind == "agent")
        .unwrap();
    assert_eq!(added.actor_id.as_deref(), Some(w.agent_id().as_str()));
}

#[tokio::test]
async fn note_and_project_limits() {
    let w = world().await;
    let p = w.create("Knob", vec![], None).await;
    let id = p.manifest.project_id.clone();
    // 500 notes, then too_many_notes.
    let mut m = manifest::parse(&std::fs::read(w.dir(&id).join("project.json")).unwrap()).unwrap();
    let note = add_note(&w.app, &w.tray(), &id, "n".into()).await.unwrap();
    m.notes = (0..500)
        .map(|_| Note {
            note_id: ids::new_id("nte"),
            ..note.clone()
        })
        .collect();
    {
        let _guard = LOCK.lock().await;
        save(&w.app, &m, Vec::new()).await.unwrap();
    }
    let r = add_note(&w.app, &w.assistant, &id, "one more".into()).await;
    assert!(
        matches!(
            r,
            Err(ServiceError::Conflict {
                code: "too_many_notes",
                ..
            })
        ),
        "{r:?}"
    );

    // An archived project takes no agent note; a person's still goes in.
    let q = w.create("Archived", vec![], None).await;
    let qid = q.manifest.project_id.clone();
    change(
        &w.app,
        &w.person,
        &qid,
        ProjectChange {
            name: None,
            status: Some(Status::Archived),
        },
    )
    .await
    .unwrap();
    let r = add_note(&w.app, &w.assistant, &qid, "x".into()).await;
    assert!(
        matches!(
            r,
            Err(ServiceError::Conflict {
                code: "project_archived",
                ..
            })
        ),
        "{r:?}"
    );
    add_note(&w.app, &w.tray(), &qid, "x".into()).await.unwrap();
    let listed = list(
        &w.app,
        &w.tray(),
        ListProjects {
            status: Some("archived".into()),
            limit: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].project_id, qid);

    // 200 active projects, then too_many_projects.
    let now = w.app.clock.now();
    let mut tx = w.app.db.write().await.unwrap();
    for i in 0..199 {
        let m = Manifest::new(ids::new_id("prj"), format!("P{i}"), now);
        index::store(&mut tx, &m, &"0".repeat(64), 10)
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();
    let r = create(
        &w.app,
        &w.assistant,
        NewProject {
            name: "One too many".into(),
            ..Default::default()
        },
    )
    .await;
    assert!(
        matches!(
            r,
            Err(ServiceError::Conflict {
                code: "too_many_projects",
                ..
            })
        ),
        "{r:?}"
    );

    // Bad list queries.
    let r = list(
        &w.app,
        &w.tray(),
        ListProjects {
            status: Some("deleted".into()),
            limit: None,
        },
    )
    .await;
    assert!(matches!(r, Err(ServiceError::BadRequest(_))));
    let r = list(
        &w.app,
        &w.tray(),
        ListProjects {
            status: None,
            limit: Some(0),
        },
    )
    .await;
    assert!(matches!(r, Err(ServiceError::BadRequest(_))));
}

// --- Delete --------------------------------------------------------------------

/// Delete is refused while a job from the project is not final; then the
/// folder, the index and the files go, and a final job keeps its history
/// with its file shown as deleted (projects spec, "HTTP API").
#[tokio::test]
async fn delete_refused_while_a_job_is_not_final() {
    let w = world().await;
    let g = w.upload(FileKind::Gcode, "knob.gcode", b"G28").await;
    let s = w.upload(FileKind::Mesh, "knob.stl", b"solid").await;
    let p = w.create("Knob", vec![g.clone(), s.clone()], None).await;
    let id = p.manifest.project_id.clone();
    let job = w.job(&g, "printing").await;
    let got = get(&w.app, &w.tray(), &id).await.unwrap();
    assert_eq!(got.manifest.jobs.len(), 1);
    assert_eq!(got.manifest.jobs[0].job_id, job);
    assert_eq!(
        got.manifest.jobs[0].printer_name.as_deref(),
        Some("Ender 3")
    );
    let listed = list(&w.app, &w.tray(), ListProjects::default())
        .await
        .unwrap();
    assert_eq!(listed[0].jobs, 1);

    let r = delete(&w.app, &w.person, &id).await;
    assert!(
        matches!(
            r,
            Err(ServiceError::Conflict {
                code: "project_in_use",
                ..
            })
        ),
        "{r:?}"
    );
    assert!(w.dir(&id).exists());

    sqlx::query("UPDATE jobs SET state = 'completed' WHERE job_id = ?")
        .bind(&job)
        .execute(w.app.db.pool())
        .await
        .unwrap();
    delete(&w.app, &w.person, &id).await.unwrap();
    assert!(!w.dir(&id).exists());
    assert!(w.index_row(&id).await.is_none());
    let mut tx = w.app.db.read().await.unwrap();
    let kept = index::file(&mut tx, &g).await.unwrap().unwrap();
    assert!(kept.deleted_at.is_some(), "the job's file shows as deleted");
    assert!(kept.project_id.is_none());
    assert!(index::file(&mut tx, &s).await.unwrap().is_none());
    tx.rollback().await.unwrap();
    assert!(crate::files::content(&w.app, &w.tray(), &g).await.is_err());
    assert!(
        w.activity()
            .await
            .iter()
            .any(|e| e.action == "project.deleted" && e.actor_kind == "person")
    );
    let r = delete(&w.app, &w.person, &id).await;
    assert!(matches!(r, Err(ServiceError::NotFound("project"))));
}

// --- Export and import -------------------------------------------------------

/// Export, then import, gives an equal project with new IDs, no approval
/// and no job (projects spec, "Export and import").
#[tokio::test]
async fn export_then_import_round_trips() {
    let w = world().await;
    let id = ids::new_id("prj");
    let (m, files) = designed(&id);
    write_folder(&w.dir(&id), &m, &files);
    // Trust the hand-made approval, as if a person approved it here.
    rebuild(&w.app).await.unwrap();
    sqlx::query(
        "UPDATE project_versions SET state = 'approved', approved_by = 'tray', approved_at = ?",
    )
    .bind(T0 + 60)
    .execute(w.app.db.pool())
    .await
    .unwrap();
    // ... with the hash of every design output it recorded (P1-24).
    sqlx::query("UPDATE design_outputs SET approved_sha256 = built_sha256")
        .execute(w.app.db.pool())
        .await
        .unwrap();
    std::fs::write(w.dir(&id).join("project.json"), m.to_bytes()).unwrap();
    let original = get(&w.app, &w.tray(), &id).await.unwrap().manifest;
    assert_eq!(
        original.designs[0].versions[0].state,
        VersionState::Approved
    );
    // A G-code file with a finished print job, too.
    let g = w
        .upload(FileKind::Gcode, "knob.gcode", b"G28\nM104 S200\n")
        .await;
    let with_job = w.create("Knob print", vec![g.clone()], None).await;
    w.job(&g, "completed").await;

    let archive = w.export(&id).await;
    let entries = entries_of(&archive);
    assert_eq!(entries[0].0, "project.json", "the manifest first");
    let names: Vec<&str> = entries[1..].iter().map(|(n, _)| n.as_str()).collect();
    let want: Vec<&str> = original.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(names, want, "exactly the manifest's files");

    w.clock.advance(3600);
    let imported = w.import(&archive).await.unwrap().manifest;
    assert_ne!(imported.project_id, original.project_id);
    assert_eq!(
        imported.imported_from,
        Some(ImportedFrom {
            project_id: original.project_id.clone(),
            exported_at: original.updated_at,
        })
    );
    assert_eq!(
        imported.name, "Amplifier knob (imported)",
        "the name was in use"
    );
    assert_eq!(imported.created_at, ts(T0 + 3600));
    assert_eq!(imported.status, Status::Active);
    // Designs: new IDs, no approval.
    let (d0, d1) = (&original.designs[0], &imported.designs[0]);
    assert_ne!(d0.design_id, d1.design_id);
    assert_eq!(d1.name, d0.name);
    assert_eq!(d1.state, DesignState::Review);
    let v1 = &d1.versions[0];
    assert_ne!(v1.version_id, d0.versions[0].version_id);
    assert_eq!(v1.state, VersionState::Built);
    assert_eq!(v1.approved, None);
    assert_eq!(
        v1.document,
        d0.versions[0]
            .document
            .replace(&d0.design_id, &d1.design_id)
    );
    // Files: the same bytes at the same paths under the new design ID.
    assert_eq!(imported.files.len(), original.files.len());
    for (a, b) in original.files.iter().zip(&imported.files) {
        assert_ne!(a.file_id, b.file_id);
        assert_eq!(b.path, a.path.replace(&d0.design_id, &d1.design_id));
        assert_eq!(
            (b.sha256.as_str(), b.bytes, b.role),
            (a.sha256.as_str(), a.bytes, a.role)
        );
        assert_eq!(b.from.design_id.as_deref(), Some(d1.design_id.as_str()));
        assert_eq!(b.from.job_id, None);
        let (_, served) = crate::files::content(&w.app, &w.tray(), &b.file_id)
            .await
            .unwrap();
        assert_eq!(folder::sha256(&served), b.sha256);
    }
    // Notes: the same text and author, marked imported, new IDs.
    assert_eq!(imported.notes.len(), 1);
    assert_eq!(imported.notes[0].text, original.notes[0].text);
    assert_eq!(imported.notes[0].author, original.notes[0].author);
    assert!(imported.notes[0].imported);
    assert_ne!(imported.notes[0].note_id, original.notes[0].note_id);
    // Its index holds no approval.
    let mut tx = w.app.db.read().await.unwrap();
    assert!(
        index::held_approvals(&mut tx, &imported.project_id)
            .await
            .unwrap()
            .is_empty()
    );
    tx.rollback().await.unwrap();

    // No print job comes in: the G-code is a file, the job stays behind.
    let archive = w.export(&with_job.manifest.project_id).await;
    let (_, json_bytes) = &entries_of(&archive)[0];
    assert_eq!(
        manifest::parse(json_bytes).unwrap().jobs.len(),
        1,
        "exported as history"
    );
    let mut jobs_before: (i64,) = sqlx::query_as("SELECT count(*) FROM jobs")
        .fetch_one(w.app.db.pool())
        .await
        .unwrap();
    let again = w.import(&archive).await.unwrap().manifest;
    assert!(again.jobs.is_empty());
    assert_eq!(again.files[0].from.job_id, None);
    let jobs_after: (i64,) = sqlx::query_as("SELECT count(*) FROM jobs")
        .fetch_one(w.app.db.pool())
        .await
        .unwrap();
    jobs_before.0 -= jobs_after.0;
    assert_eq!(jobs_before.0, 0, "no job was made");

    // Imported again: equal to the first import but for IDs and times.
    let log = w.activity().await;
    assert!(
        log.iter()
            .any(|e| e.action == "project.exported" && e.actor_kind == "person")
    );
    assert!(log.iter().any(|e| e.action == "project.imported"
        && e.subject.as_deref() == Some(imported.project_id.as_str())));
}

/// The zip slip: no entry name may reach outside the project (projects
/// spec, "Export and import"): `..`, an absolute path, a drive, a
/// backslash, a colon, a device name. Each is refused, and nothing is
/// written anywhere.
#[tokio::test]
async fn import_refuses_paths_outside_the_project() {
    let w = world().await;
    let good = small_archive(&w).await;
    let entries = entries_of(&good);
    let (manifest_bytes, stl) = (entries[0].1.clone(), entries[1].1.clone());
    let path = entries[1].0.clone();
    let outside = w._dir.0.join("escaped");
    for evil in [
        "../escaped",
        "models/../../escaped",
        "models/../../../../../../tmp/escaped",
        "/tmp/escaped",
        "/etc/passwd",
        "C:/Windows/escaped",
        "C:escaped",
        "models\\..\\..\\escaped",
        "..\\escaped",
        "models/a:b",
        "models/CON",
        "\\\\server\\share\\escaped",
        "models/./x.stl",
    ] {
        // The entry renamed, and the manifest naming it too: the path rule
        // refuses it either way.
        let text = String::from_utf8(manifest_bytes.clone()).unwrap();
        let renamed = text.replace(&path, &evil.replace('\\', "\\\\"));
        let archive = zip_of(&[("project.json", renamed.as_bytes()), (evil, &stl)]);
        let why = refused(w.import(&archive).await);
        assert!(
            why.contains("path") || why.contains("refused"),
            "{evil}: {why}"
        );
        // And with the manifest as it was.
        let archive = zip_of(&[("project.json", &manifest_bytes), (evil, &stl)]);
        refused(w.import(&archive).await);
    }
    assert!(!outside.exists(), "nothing escaped");
    nothing_stored(&w, 1).await;
    // The good one goes in.
    w.import(&good).await.unwrap();
}

/// Each of the other import refusals, one rule at a time (projects spec,
/// "Export and import"), and nothing is stored for any of them.
#[tokio::test]
async fn import_refusals() {
    let w = world().await;
    let good = small_archive(&w).await;
    let e = entries_of(&good);
    let (mj, stl) = (e[0].1.clone(), e[1].1.clone());
    let path = e[1].0.clone();
    let mut cases: Vec<(&str, Vec<u8>)> = vec![
        ("not a ZIP", b"PK but not really".to_vec()),
        ("empty", zip_of(&[])),
    ];
    cases.push((
        "manifest not first",
        zip_of(&[(&path, &stl), ("project.json", &mj)]),
    ));
    cases.push(("no manifest", zip_of(&[(&path, &stl)])));
    cases.push((
        "an extra entry",
        zip_of(&[
            ("project.json", &mj),
            (&path, &stl),
            ("files/extra.txt", b"x"),
        ]),
    ));
    cases.push(("a missing file", zip_of(&[("project.json", &mj)])));
    cases.push((
        "a wrong hash",
        zip_of(&[("project.json", &mj), (&path, b"solid brackeX")]),
    ));
    cases.push((
        "a wrong size",
        zip_of(&[("project.json", &mj), (&path, b"solid")]),
    ));
    let mut m = manifest::parse(&mj).unwrap();
    m.notes[0].text = String::new();
    cases.push((
        "a manifest off the schema",
        zip_of(&[("project.json", &m.to_bytes()), (&path, &stl)]),
    ));
    let text = String::from_utf8(mj.clone()).unwrap();
    let twice = text.replacen("\"name\":", "\"name\": \"x\", \"name\":", 1);
    cases.push((
        "a key twice",
        zip_of(&[("project.json", twice.as_bytes()), (&path, &stl)]),
    ));

    // A link and a folder entry.
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    zip.start_file("project.json", opts).unwrap();
    zip.write_all(&mj).unwrap();
    zip.add_symlink(path.as_str(), "/etc/passwd", opts).unwrap();
    cases.push(("a link", zip.finish().unwrap().into_inner()));
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file("project.json", opts).unwrap();
    zip.write_all(&mj).unwrap();
    zip.add_directory("models/", opts).unwrap();
    zip.start_file(path.as_str(), opts).unwrap();
    zip.write_all(&stl).unwrap();
    cases.push(("a folder entry", zip.finish().unwrap().into_inner()));

    // The same entry twice: written under another name of the same length,
    // then renamed in the archive's bytes.
    let other = format!("{}X", &path[..path.len() - 1]);
    let mut twice = zip_of(&[("project.json", &mj), (&path, &stl), (&other, &stl)]);
    let (from, to) = (other.as_bytes(), path.as_bytes());
    let mut i = 0;
    while i + from.len() <= twice.len() {
        if &twice[i..i + from.len()] == from {
            twice[i..i + from.len()].copy_from_slice(to);
        }
        i += 1;
    }
    cases.push(("an entry twice", twice));

    // A ZIP bomb: an entry more than 200 times its compressed size.
    let zeros = vec![0u8; 1 << 20];
    let mut bomb_m = manifest::parse(&mj).unwrap();
    bomb_m.files[0].sha256 = folder::sha256(&zeros);
    bomb_m.files[0].bytes = zeros.len() as u64;
    cases.push((
        "a ratio over 200",
        zip_of(&[("project.json", &bomb_m.to_bytes()), (&path, &zeros)]),
    ));

    for (what, archive) in &cases {
        let why = refused(w.import(archive).await);
        assert!(!why.is_empty(), "{what}");
    }
    nothing_stored(&w, 1).await;

    // The size limits, with small ones (the real ones are 4 GiB, 20 001
    // entries and 8 GiB).
    let small = Limits {
        archive_bytes: good.len() as u64 - 1,
        ..Limits::default()
    };
    assert!(refused(w.import_with(&good, small).await).contains("4 GiB"));
    let few = Limits {
        entries: 1,
        ..Limits::default()
    };
    assert!(refused(w.import_with(&good, few).await).contains("too many entries"));
    let total = Limits {
        total_bytes: mj.len() as u64,
        ..Limits::default()
    };
    assert!(refused(w.import_with(&good, total).await).contains("8 GiB"));
    assert_eq!(archive::MAX_ARCHIVE_BYTES, 4 << 30);
    assert_eq!(archive::MAX_ENTRIES, 20_001);
    assert_eq!(archive::MAX_TOTAL_BYTES, 8 << 30);
    assert_eq!(archive::MAX_RATIO, 200);
    nothing_stored(&w, 1).await;
    w.import(&good).await.unwrap();
}

/// A manifest claiming an approval and print jobs brings neither (projects
/// spec, "Import": no approval, no print job).
#[tokio::test]
async fn import_never_trusts_approvals_or_jobs() {
    let w = world().await;
    let (mut m, files) = designed(&ids::new_id("prj"));
    m.jobs.push(JobEntry {
        job_id: ids::new_id("job"),
        name: "Knob".into(),
        printer_id: ids::new_id("prn"),
        printer_name: Some("Ender 3".into()),
        state: "printing".into(),
        design_id: Some(m.designs[0].design_id.clone()),
        version: Some(1),
        piece: None,
        gcode_file_id: None,
        created_at: ts(T0),
        updated_at: ts(T0),
    });
    let mj = m.to_bytes();
    let mut entries: Vec<(String, Vec<u8>)> = vec![("project.json".into(), mj)];
    for f in &m.files {
        let bytes = files.iter().find(|(p, _)| p == &f.path).unwrap().1.clone();
        entries.push((f.path.clone(), bytes));
    }
    let p = w.import(&rezip(&entries)).await.unwrap().manifest;
    assert_eq!(p.designs[0].versions[0].state, VersionState::Built);
    assert_eq!(p.designs[0].versions[0].approved, None);
    assert_ne!(p.designs[0].state, DesignState::Approved);
    assert!(p.jobs.is_empty());
    let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM jobs")
        .fetch_one(w.app.db.pool())
        .await
        .unwrap();
    assert_eq!(n, 0);
    let mut tx = w.app.db.read().await.unwrap();
    assert!(
        index::held_approvals(&mut tx, &p.project_id)
            .await
            .unwrap()
            .is_empty()
    );
    tx.rollback().await.unwrap();
    // Its versions' model files are design outputs all the same, linked to
    // their version and never approved (migration 0012): slicing them by
    // `file_id` is `design_not_approved`, like any unapproved design's.
    let mut linked: Vec<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT o.output, o.version_id, o.approved_sha256 FROM design_outputs o
           JOIN files f ON f.file_id = o.file_id WHERE f.project_id = ?",
    )
    .bind(&p.project_id)
    .fetch_all(w.app.db.pool())
    .await
    .unwrap();
    linked.sort();
    let version_id = p.designs[0].versions[0].version_id.clone();
    assert_eq!(
        linked,
        vec![
            ("stl".to_owned(), version_id.clone(), None),
            ("threemf".to_owned(), version_id, None),
        ],
        "the STL and 3MF, not the design document or the photo"
    );

    // Without its exports a version comes in build_failed, its design in
    // intake.
    let (m2, files2) = designed(&ids::new_id("prj"));
    let mut m2 = m2;
    m2.files.retain(|f| f.role != Role::Model);
    let mut entries = vec![("project.json".to_owned(), m2.to_bytes())];
    for f in &m2.files {
        entries.push((
            f.path.clone(),
            files2.iter().find(|(p, _)| p == &f.path).unwrap().1.clone(),
        ));
    }
    let p2 = w.import(&rezip(&entries)).await.unwrap().manifest;
    assert_eq!(p2.designs[0].versions[0].state, VersionState::BuildFailed);
    assert_eq!(p2.designs[0].state, DesignState::Intake);

    // A design document that is not a JSON object is refused.
    let (m3, mut files3) = designed(&ids::new_id("prj"));
    let mut m3 = m3;
    files3[0].1 = b"[1, 2, 3]".to_vec();
    m3.files[0].sha256 = folder::sha256(&files3[0].1);
    m3.files[0].bytes = files3[0].1.len() as u64;
    let mut entries = vec![("project.json".to_owned(), m3.to_bytes())];
    for f in &m3.files {
        entries.push((
            f.path.clone(),
            files3.iter().find(|(p, _)| p == &f.path).unwrap().1.clone(),
        ));
    }
    assert!(refused(w.import(&rezip(&entries)).await).contains("design document"));
}

// --- Who may do what ---------------------------------------------------------

/// An HTTP request through the loopback listener with a raw body.
async fn raw(
    router: &axum::Router,
    method: Method,
    path: &str,
    token: &str,
    content_type: &str,
    body: Vec<u8>,
) -> (StatusCode, Vec<u8>, axum::http::HeaderMap) {
    let req = Request::builder()
        .method(method)
        .uri(path)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, content_type)
        .body(Body::from(body))
        .unwrap();
    let res = router.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let headers = res.headers().clone();
    let bytes = res.into_body().collect().await.unwrap().to_bytes().to_vec();
    (status, bytes, headers)
}

/// No agent deletes a project or a person's note: there is no tool for it
/// (`request_project_change` answers `human_only`), and every person route
/// answers an agent `403 human_only` and logs the attempt; nothing changes
/// (projects spec, "Notes" and "HTTP API"; safety policy, "Designs (P1)").
#[tokio::test]
async fn agent_cannot_delete_a_project_or_a_persons_note() {
    let w = testing::World::new().await;
    let (agent, token) = w
        .grant(json!(["view", "design", "prepare", "print", "control"]))
        .await;
    let tray = w.tray().to_owned();

    // The agent makes a project and a note (its tools); the person a note.
    let created = crate::tools::call(&w.app, &agent, "create_project", json!({"name": "Knob"}))
        .await
        .unwrap();
    let id = created.result["project"]["project_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let agent_note = crate::tools::call(
        &w.app,
        &agent,
        "add_project_note",
        json!({"project_id": id, "text": "A 6 mm D-shaft."}),
    )
    .await
    .unwrap();
    let agent_note = agent_note.result["note"]["note_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, res) = call(
        &w.loopback,
        Method::POST,
        &format!("/v1/projects/{id}/notes"),
        Some(&tray),
        Some(json!({"text": "Printed in PETG."})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{res}");
    let person_note = res["note"]["note_id"].as_str().unwrap().to_owned();
    assert_eq!(res["note"]["author"]["kind"], "person");

    // No tool deletes or edits: the registry has none, and asking answers
    // human_only with where the person does it.
    for d in crate::tools::registry() {
        for word in [
            "delete", "remove", "edit", "rename", "archive", "export", "import",
        ] {
            assert!(
                !d.name.contains(word),
                "{} looks like a person's action",
                d.name
            );
        }
    }
    for action in [
        "delete",
        "delete_note",
        "edit_note",
        "rename",
        "archive",
        "export",
    ] {
        let err = crate::tools::call(
            &w.app,
            &agent,
            "request_project_change",
            json!({"action": action, "project_id": id}),
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "human_only", "{action}");
        let detail = err.detail.unwrap();
        assert_eq!(detail["where"]["path"], json!(format!("projects/{id}")));
        assert_eq!(detail["where"]["surfaces"], json!(["app", "tray"]));
    }
    let err = crate::tools::call(
        &w.app,
        &agent,
        "request_project_change",
        json!({"action": "import"}),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "human_only");

    // Every person route refuses the agent's credential.
    let routes: Vec<(Method, String, Option<Value>)> = vec![
        (Method::DELETE, format!("/v1/projects/{id}"), None),
        (
            Method::DELETE,
            format!("/v1/projects/{id}/notes/{person_note}"),
            None,
        ),
        (
            Method::DELETE,
            format!("/v1/projects/{id}/notes/{agent_note}"),
            None,
        ),
        (
            Method::PATCH,
            format!("/v1/projects/{id}/notes/{person_note}"),
            Some(json!({"text": "changed"})),
        ),
        (
            Method::PATCH,
            format!("/v1/projects/{id}/notes/{agent_note}"),
            Some(json!({"text": "changed"})),
        ),
        (
            Method::PATCH,
            format!("/v1/projects/{id}"),
            Some(json!({"name": "Renamed"})),
        ),
        (
            Method::PATCH,
            format!("/v1/projects/{id}"),
            Some(json!({"status": "archived"})),
        ),
        (
            Method::POST,
            format!("/v1/projects/{id}/notes"),
            Some(json!({"text": "x"})),
        ),
        (Method::GET, format!("/v1/projects/{id}/export"), None),
        (
            Method::POST,
            "/v1/projects/import".into(),
            Some(json!({"file_id": ids::new_id("fil")})),
        ),
        (Method::POST, "/v1/projects/rebuild".into(), None),
    ];
    for (method, path, body) in &routes {
        let (status, res) = call(
            &w.loopback,
            method.clone(),
            path,
            Some(&token),
            body.clone(),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}: {res}");
        assert_eq!(res["error"]["code"], "human_only", "{method} {path}");
    }
    // The archive as the body, too: refused before it is read.
    let (status, _, _) = raw(
        &w.loopback,
        Method::POST,
        "/v1/projects/import",
        &token,
        "application/zip",
        b"PK\x03\x04".to_vec(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Nothing changed.
    let (status, res) = call(
        &w.loopback,
        Method::GET,
        &format!("/v1/projects/{id}"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(res["project"]["name"], "Knob");
    assert_eq!(res["project"]["status"], "active");
    let notes: Vec<&str> = res["project"]["notes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["note_id"].as_str().unwrap())
        .collect();
    assert_eq!(notes, vec![agent_note.as_str(), person_note.as_str()]);
    assert_eq!(res["project"]["notes"][0]["text"], "A 6 mm D-shaft.");
    let mut tx = w.app.db.read().await.unwrap();
    let log = crate::activity::recent(&mut tx, 500).await.unwrap();
    tx.rollback().await.unwrap();
    let refusals = log
        .iter()
        .filter(|e| e.action == "human_only.refused")
        .count();
    assert_eq!(refusals, routes.len() + 1, "every attempt is logged");

    // The person does each of them.
    let (status, res) = call(
        &w.loopback,
        Method::PATCH,
        &format!("/v1/projects/{id}/notes/{agent_note}"),
        Some(&tray),
        Some(json!({"text": "A 6 mm D-shaft, flat at 4.5 mm."})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(res["note"]["author"]["kind"], "agent", "the author stays");
    let (status, _) = call(
        &w.loopback,
        Method::DELETE,
        &format!("/v1/projects/{id}/notes/{agent_note}"),
        Some(&tray),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, res) = call(
        &w.loopback,
        Method::PATCH,
        &format!("/v1/projects/{id}"),
        Some(&tray),
        Some(json!({"name": "Amp knob", "status": "archived"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(res["project"]["status"], "archived");
    let (status, archive, headers) = raw(
        &w.loopback,
        Method::GET,
        &format!("/v1/projects/{id}/export"),
        &tray,
        "application/json",
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "application/zip");
    assert_eq!(
        headers[header::CONTENT_DISPOSITION],
        "attachment; filename=\"Amp_knob.refab\""
    );
    assert_eq!(entries_of(&archive)[0].0, "project.json");
    let (status, body, _) = raw(
        &w.loopback,
        Method::POST,
        "/v1/projects/import",
        &tray,
        "application/zip",
        archive,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&body)
    );
    let (status, res, _) = raw(
        &w.loopback,
        Method::POST,
        "/v1/projects/import",
        &tray,
        "application/zip",
        b"not a zip".to_vec(),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let res: Value = serde_json::from_slice(&res).unwrap();
    assert_eq!(res["error"]["code"], "bad_project");
    let (status, res) = call(
        &w.loopback,
        Method::POST,
        "/v1/projects/rebuild",
        Some(&tray),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{res}");
    let (status, _) = call(
        &w.loopback,
        Method::DELETE,
        &format!("/v1/projects/{id}"),
        Some(&tray),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = call(
        &w.loopback,
        Method::GET,
        &format!("/v1/projects/{id}"),
        Some(&tray),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// Reading takes `view`; no credential gets `401`; the lists and the files
/// route answer as the spec says.
#[tokio::test]
async fn reading_routes() {
    let w = testing::World::new().await;
    let tray = w.tray().to_owned();
    let (_, viewer) = w.grant(json!(["view"])).await;
    let (status, _) = call(&w.loopback, Method::GET, "/v1/projects", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, res, _) = raw(
        &w.loopback,
        Method::POST,
        "/v1/files?kind=mesh&name=knob.stl",
        &tray,
        "model/stl",
        b"solid knob".to_vec(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let file: Value = serde_json::from_slice(&res).unwrap();
    let file_id = file["file"]["file_id"].as_str().unwrap().to_owned();
    let person = Person::new(PersonVia::Tray, w.app.install.person_id.clone());
    let p = create(
        &w.app,
        &Principal::Person(person),
        NewProject {
            name: "Knob".into(),
            file_ids: vec![file_id.clone()],
            note: None,
        },
    )
    .await
    .unwrap();
    let id = p.manifest.project_id;

    let (status, res) = call(
        &w.loopback,
        Method::GET,
        "/v1/projects?status=all&limit=5",
        Some(&viewer),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{res}");
    let s = &res["projects"][0];
    assert_eq!(s["project_id"], json!(id));
    assert_eq!(
        (s["files"].as_u64(), s["notes"].as_u64(), s["jobs"].as_u64()),
        (Some(1), Some(0), Some(0))
    );
    let (status, _) = call(
        &w.loopback,
        Method::GET,
        "/v1/projects?limit=500",
        Some(&viewer),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, res) = call(
        &w.loopback,
        Method::GET,
        &format!("/v1/projects/{id}/files?role=model"),
        Some(&viewer),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(res["files"][0]["file_id"], json!(file_id));
    assert_eq!(res["files"][0]["path"], "models/knob.stl");
    let (status, res) = call(
        &w.loopback,
        Method::GET,
        &format!("/v1/projects/{id}/files?role=photo"),
        Some(&viewer),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(res["files"], json!([]));
    let (status, _) = call(
        &w.loopback,
        Method::GET,
        &format!("/v1/projects/{id}"),
        Some(&viewer),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    for missing in [ids::new_id("prj"), "prj_../x".into(), "x".into()] {
        let (status, _) = call(
            &w.loopback,
            Method::GET,
            &format!("/v1/projects/{missing}"),
            Some(&viewer),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");
    }
    // The file is still served by its ID.
    let (status, body, _) = raw(
        &w.loopback,
        Method::GET,
        &format!("/v1/files/{file_id}/content"),
        &viewer,
        "",
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, b"solid knob");
}

/// The project tools through the real services: what they return fits
/// their output schemas, and an agent's create and note record the agent.
#[tokio::test]
async fn project_tools_on_the_real_services() {
    let w = world().await;
    let agent = w.agent_id();
    let f = w.upload(FileKind::Mesh, "knob.stl", b"solid knob").await;
    let out = crate::tools::call(
        &w.app,
        &agent,
        "create_project",
        json!({"name": "Knob", "file_ids": [f], "note": "A 6 mm D-shaft."}),
    )
    .await
    .unwrap();
    crate::tools::check_output("create_project", &out.result).unwrap();
    let id = out.result["project"]["project_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(out.result["project"]["notes"][0]["author"]["kind"], "agent");
    let note = crate::tools::call(
        &w.app,
        &agent,
        "add_project_note",
        json!({"project_id": id, "text": "PETG."}),
    )
    .await
    .unwrap();
    crate::tools::check_output("add_project_note", &note.result).unwrap();
    let got = crate::tools::call(&w.app, &agent, "get_project", json!({"project_id": id}))
        .await
        .unwrap();
    crate::tools::check_output("get_project", &got.result).unwrap();
    assert_eq!(
        got.result["project"]["notes"][0]["text"], "PETG.",
        "newest first"
    );
    let listed = crate::tools::call(&w.app, &agent, "list_projects", json!({}))
        .await
        .unwrap();
    crate::tools::check_output("list_projects", &listed.result).unwrap();
    assert_eq!(listed.result["projects"].as_array().unwrap().len(), 1);

    // A file of another project is bad_input; an unknown one not_found; an
    // unknown project not_found.
    let err = crate::tools::call(
        &w.app,
        &agent,
        "create_project",
        json!({"name": "B", "file_ids": [f]}),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "bad_input");
    let err = crate::tools::call(
        &w.app,
        &agent,
        "create_project",
        json!({"name": "B", "file_ids": [ids::new_id("fil")]}),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "not_found");
    let err = crate::tools::call(
        &w.app,
        &agent,
        "get_project",
        json!({"project_id": ids::new_id("prj")}),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "not_found");
}
