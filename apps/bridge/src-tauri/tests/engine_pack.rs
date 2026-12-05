//! The scan engine (P1-26; ADR-0043; `worker-protocol.md`, "Adding,
//! updating and removing it"; `desktop-app.md`, Settings › Scanning): the
//! download checked against the built-in size and SHA-256, the URL made
//! from compile-time values only, the pack's checks, the atomic move, the
//! server's hold, the press behind each action, and a development build
//! that offers nothing. Against a temporary install folder, a local HTTP
//! server and a stand-in for the server's hold and reload.

use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use refab_bridge::engine_pack::folder::{self, EnginesDir};
use refab_bridge::engine_pack::{
    APP_VERSION, Action, BuiltIn, ENGINE_PROGRAMS, EngineServer, ScanEngine, check, download, hex,
    pack_file_name, pack_url, redirect_allowed, unpack,
};
use refab_bridge::http::{ApiError, TrayClient};
use refab_bridge::window::activation::{Activation, ActivationGuard};
use refab_bridge::window::gateway::{WindowRequest, forward};
use refab_bridge::window::routes::ROUTES;
use refab_bridge::window::{COMMANDS, PRESS_COMMANDS};
use refab_bridge_core::protocol::{Secret, TokenKeySet};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use zip::write::SimpleFileOptions;

fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn repo_root() -> PathBuf {
    manifest_dir().join("../../..")
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .replace("\r\n", "\n")
}

// --- Packs, made here ------------------------------------------------------------

fn engine_json(build: &str, version: &str) -> String {
    json!({"name": "alicevision", "version": version, "build": build, "build_id": "test",
        "programs_dir": "bin",
        "pipelines": {"full": {"tiers": ["cuda"]}, "draft": {"tiers": ["cpu"]}},
        "cuda": {"min_compute_capability": "5.0", "min_driver_cuda": "12.9"},
        "licences_dir": "licenses"})
    .to_string()
}

/// A pack zip with these entries, as `release.py engine-pack` writes one:
/// plain files at the top, Deflated.
fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, bytes) in entries {
        zip.start_file(*name, options).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// A good pack: engine.json, two listed programs, a DLL, the data and the
/// notices.
fn good_pack(version: &str) -> Vec<u8> {
    let manifest = engine_json("refab", version);
    zip_of(&[
        ("engine.json", manifest.as_bytes()),
        ("bin/aliceVision_cameraInit.exe", b"MZ camera"),
        ("bin/aliceVision_meshing.exe", b"MZ meshing"),
        ("bin/aliceVision_sfm.dll", b"MZ dll"),
        ("share/aliceVision/cameraSensors.db", b"sensors"),
        ("licenses/licences.md", b"notices"),
    ])
}

fn built_in_for(bytes: &[u8]) -> BuiltIn {
    BuiltIn {
        file: pack_file_name(APP_VERSION),
        size: bytes.len() as u64,
        sha256: hex(&Sha256::digest(bytes)),
    }
}

// --- A local HTTP server -----------------------------------------------------

/// How the server answers.
#[derive(Clone)]
struct Serve {
    body: Vec<u8>,
    /// The `Content-Length` sent; `None` sends none and closes at the end.
    length: Option<u64>,
    /// Send only this many bytes of the body, then close.
    cut_after: Option<usize>,
    status: u16,
}

impl Serve {
    fn ok(body: &[u8]) -> Serve {
        Serve {
            body: body.to_vec(),
            length: Some(body.len() as u64),
            cut_after: None,
            status: 200,
        }
    }
}

async fn http_server(serve: Serve) -> (SocketAddr, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let counted = hits.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            counted.fetch_add(1, Ordering::SeqCst);
            let serve = serve.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut byte = [0u8; 1];
                while !buf.ends_with(b"\r\n\r\n") {
                    if socket.read(&mut byte).await.unwrap_or(0) == 0 {
                        return;
                    }
                    buf.push(byte[0]);
                }
                let mut head = format!("HTTP/1.1 {} X\r\nConnection: close\r\n", serve.status);
                if let Some(len) = serve.length {
                    head.push_str(&format!("Content-Length: {len}\r\n"));
                }
                head.push_str("\r\n");
                let _ = socket.write_all(head.as_bytes()).await;
                let body = match serve.cut_after {
                    Some(n) => &serve.body[..n],
                    None => &serve.body[..],
                };
                let _ = socket.write_all(body).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    (addr, hits)
}

// --- A stand-in for the server's hold and reload ------------------------------

#[derive(Default)]
struct FakeServer {
    calls: Mutex<Vec<&'static str>>,
    scan_running: bool,
    /// W-11: a need wants the engine (the end of a download clears it).
    wanted: Mutex<bool>,
    /// W-11: the progress reported, in order.
    reports: Mutex<Vec<serde_json::Value>>,
    /// What `alicevision\engine.json` held at each reload.
    seen: Mutex<Vec<Option<String>>>,
    engines: Option<PathBuf>,
}

impl FakeServer {
    fn for_engines(engines: &Path) -> FakeServer {
        FakeServer {
            engines: Some(engines.to_owned()),
            ..FakeServer::default()
        }
    }

    fn calls(&self) -> Vec<&'static str> {
        self.calls.lock().unwrap().clone()
    }
}

impl EngineServer for FakeServer {
    async fn hold(&self) -> Result<(), ApiError> {
        self.calls.lock().unwrap().push("hold");
        if self.scan_running {
            return Err(ApiError {
                status: Some(409),
                code: "scan_running".into(),
                message: "A scan is running. Try again once it is done.".into(),
            });
        }
        Ok(())
    }

    async fn reload(&self) -> Result<(), ApiError> {
        self.calls.lock().unwrap().push("reload");
        if let Some(engines) = &self.engines {
            self.seen
                .lock()
                .unwrap()
                .push(std::fs::read_to_string(engines.join("alicevision/engine.json")).ok());
        }
        Ok(())
    }

    async fn wanted(&self) -> Result<bool, ApiError> {
        Ok(*self.wanted.lock().unwrap())
    }

    async fn progress(&self, report: serde_json::Value) -> Result<(), ApiError> {
        if matches!(report["step"].as_str(), Some("done" | "failed")) {
            *self.wanted.lock().unwrap() = false;
        }
        self.reports.lock().unwrap().push(report);
        Ok(())
    }
}

struct Install {
    dir: tempfile::TempDir,
}

impl Install {
    fn new() -> Install {
        Install {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn engines(&self) -> PathBuf {
        self.path().join("engines")
    }

    /// What is in `engines\`, sorted.
    fn listing(&self) -> Vec<String> {
        let mut names: Vec<String> = match std::fs::read_dir(self.engines()) {
            Ok(entries) => entries
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect(),
            Err(_) => Vec::new(),
        };
        names.sort();
        names
    }

    fn engine_json(&self) -> Option<String> {
        std::fs::read_to_string(self.engines().join("alicevision/engine.json")).ok()
    }

    /// A pack in place, as a person copied it by hand.
    fn put_pack(&self, version: &str) {
        let live = self.engines().join("alicevision");
        std::fs::create_dir_all(live.join("bin")).unwrap();
        std::fs::write(live.join("engine.json"), engine_json("refab", version)).unwrap();
        std::fs::write(live.join("bin/aliceVision_meshing.exe"), b"MZ old").unwrap();
    }

    fn scan_engine(&self, built_in: Option<BuiltIn>, addr: Option<SocketAddr>) -> ScanEngine {
        let url = addr.map_or_else(String::new, |a| {
            format!(
                "http://{a}/download/v{APP_VERSION}/{}",
                pack_file_name(APP_VERSION)
            )
        });
        ScanEngine::with_source(self.path(), built_in, url, TrayClient::http())
    }
}

// --- The download -----------------------------------------------------------

#[tokio::test]
async fn engine_pack_download_checks_size_and_sha256_before_opening() {
    let pack = good_pack("3.3.7");
    let expected = built_in_for(&pack);
    let mut other = pack.clone();
    let last = other.len() - 1;
    other[last] ^= 0xff;
    let mut longer = pack.clone();
    longer.extend_from_slice(b"more");
    let cases = [
        // A wrong size, said before the body.
        (
            "wrong size",
            Serve {
                length: Some(pack.len() as u64 + 1),
                ..Serve::ok(&longer)
            },
        ),
        // The right size and a wrong SHA-256.
        ("wrong sha256", Serve::ok(&other)),
        // Cut off: the length says all of it, the connection closes early.
        (
            "cut off",
            Serve {
                cut_after: Some(pack.len() / 2),
                ..Serve::ok(&pack)
            },
        ),
        // No length given, more bytes than the size.
        (
            "too long",
            Serve {
                length: None,
                ..Serve::ok(&longer)
            },
        ),
        // No length given, fewer.
        (
            "too short",
            Serve {
                length: None,
                cut_after: Some(pack.len() - 1),
                ..Serve::ok(&pack)
            },
        ),
        (
            "not found",
            Serve {
                status: 404,
                ..Serve::ok(b"Not Found")
            },
        ),
    ];
    for (what, serve) in cases {
        let install = Install::new();
        let (addr, hits) = http_server(serve).await;
        let engine = install.scan_engine(Some(expected.clone()), Some(addr));
        let server = FakeServer::default();
        let e = engine
            .run(Action::Add, Some(&server))
            .await
            .expect_err(what);
        assert!(
            ["mismatch", "unreachable"].contains(&e.code),
            "{what}: {e:?}"
        );
        assert_eq!(hits.load(Ordering::SeqCst), 1, "{what}");
        assert!(
            install.listing().is_empty(),
            "{what}: {:?}",
            install.listing()
        );
        assert!(server.calls().is_empty(), "{what}: the server was asked");
        assert!(engine.status().installed.is_none());
        let last = engine.status().last.unwrap();
        assert!(!last.ok);
    }

    // The download alone: a mismatch removes the partial file.
    let dir = tempfile::tempdir().unwrap();
    let (addr, _) = http_server(Serve::ok(&other)).await;
    let dest = dir.path().join("x.partial");
    let done = AtomicU64::new(0);
    let e = download::download(
        &TrayClient::http(),
        &format!("http://{addr}/x"),
        &expected,
        &dest,
        &done,
    )
    .await
    .unwrap_err();
    assert_eq!(e.code, "mismatch");
    assert!(!dest.exists());
    // A match is kept, and the progress counted every byte.
    let (addr, _) = http_server(Serve::ok(&pack)).await;
    download::download(
        &TrayClient::http(),
        &format!("http://{addr}/x"),
        &expected,
        &dest,
        &done,
    )
    .await
    .unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), pack);
    assert_eq!(done.load(Ordering::SeqCst), pack.len() as u64);
}

#[test]
fn engine_pack_url_is_this_versions_release_only() {
    assert_eq!(
        pack_url("MHughesDev/refab", "0.4.2", "Refab_0.4.2_engine-pack.zip"),
        "https://github.com/MHughesDev/refab/releases/download/v0.4.2/Refab_0.4.2_engine-pack.zip"
    );
    let built_in = BuiltIn {
        file: pack_file_name(APP_VERSION),
        size: 10,
        sha256: "ab".repeat(32),
    };
    assert_eq!(
        built_in.url(),
        format!(
            "https://github.com/{}/releases/download/v{APP_VERSION}/Refab_{APP_VERSION}_engine-pack.zip",
            refab_bridge::updater::release::repository()
        )
    );
    // Only this version's file name is taken as built-in.
    assert!(
        BuiltIn::from_values(
            Some("Refab_0.0.1_engine-pack.zip"),
            Some("10"),
            Some(&"ab".repeat(32)),
            "0.1.0"
        )
        .is_err()
    );
    for (file, size, sha) in [
        ("Refab_0.1.0_engine-pack.zip", "0", "ab".repeat(32)),
        ("Refab_0.1.0_engine-pack.zip", "2147483648", "ab".repeat(32)),
        ("Refab_0.1.0_engine-pack.zip", "ten", "ab".repeat(32)),
        ("Refab_0.1.0_engine-pack.zip", "10", "zz".repeat(32)),
        ("Refab_0.1.0_engine-pack.zip", "10", "ab".repeat(31)),
        ("../Refab_0.1.0_engine-pack.zip", "10", "ab".repeat(32)),
    ] {
        assert!(
            BuiltIn::from_values(Some(file), Some(size), Some(&sha), "0.1.0").is_err(),
            "{file} {size} {sha}"
        );
    }
    let ok = BuiltIn::from_values(
        Some("Refab_0.1.0_engine-pack.zip"),
        Some("1503238553"),
        Some(&"AB".repeat(32)),
        "0.1.0",
    )
    .unwrap()
    .unwrap();
    assert_eq!(ok.size, 1_503_238_553);
    assert_eq!(ok.sha256, "ab".repeat(32));

    // Redirects: GitHub's release hosts over https only.
    for good in [
        "https://github.com/MHughesDev/refab/releases/download/v0.1.0/x.zip",
        "https://objects.githubusercontent.com/github-production-release-asset/1?x=y",
        "https://release-assets.githubusercontent.com/github-production-release-asset/1",
    ] {
        assert!(redirect_allowed(&good.parse().unwrap()), "{good}");
    }
    for bad in [
        "http://github.com/x",
        "https://github.com:8443/x",
        "https://user:pw@github.com/x",
        "https://evil.example/x",
        "https://github.com.evil.example/x",
        "https://raw.githubusercontent.com/x",
        "https://127.0.0.1/x",
    ] {
        assert!(!redirect_allowed(&bad.parse().unwrap()), "{bad}");
    }

    // The shell makes the one engine from the build's values; the URL comes
    // from nothing the server, the manifest or the window gives.
    let shell = read(&manifest_dir().join("src/shell/mod.rs"));
    assert!(shell.contains("ScanEngine::for_install("));
    assert!(!shell.contains("with_source"));
    let module = read(&manifest_dir().join("src/engine_pack/mod.rs"));
    let start = module.find("pub fn for_install(").unwrap();
    let body = &module[start..start + module[start..].find("\n    }\n").unwrap()];
    assert!(body.contains("BuiltIn::from_build()"));
    assert!(body.contains("BuiltIn::url"));
    let start = module.find("pub fn url(&self) -> String").unwrap();
    let body = &module[start..start + module[start..].find("\n    }\n").unwrap()];
    let words: String = body.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        words.contains("pack_url( crate::updater::release::repository(), APP_VERSION, &self.file"),
        "{words}"
    );
}

// --- The pack's checks --------------------------------------------------------

async fn add_from(
    pack: &[u8],
) -> (
    Install,
    Result<String, refab_bridge::engine_pack::PackError>,
) {
    let install = Install::new();
    let (addr, _) = http_server(Serve::ok(pack)).await;
    let engine = install.scan_engine(Some(built_in_for(pack)), Some(addr));
    let server = FakeServer::default();
    let outcome = engine.run(Action::Add, Some(&server)).await;
    if outcome.is_err() {
        assert!(server.calls().is_empty(), "the server was asked");
    }
    (install, outcome)
}

#[tokio::test]
async fn engine_pack_with_an_unlisted_program_is_refused() {
    let manifest = engine_json("refab", "3.3.7");
    for (what, extra) in [
        ("unlisted in bin", "bin/aliceVision_somethingElse.exe"),
        ("unlisted, upper case", "bin/TOOL.EXE"),
        ("listed, outside bin", "share/aliceVision_meshing.exe"),
        ("listed, at the top", "aliceVision_meshing.exe"),
        ("listed, deeper in bin", "bin/x/aliceVision_meshing.exe"),
    ] {
        let pack = zip_of(&[
            ("engine.json", manifest.as_bytes()),
            ("bin/aliceVision_cameraInit.exe", b"MZ"),
            (extra, b"MZ"),
        ]);
        let (install, outcome) = add_from(&pack).await;
        let e = outcome.expect_err(what);
        assert_eq!(e.code, "bad_pack", "{what}: {e:?}");
        assert!(e.message.contains("firewall"), "{what}: {}", e.message);
        assert!(
            install.listing().is_empty(),
            "{what}: {:?}",
            install.listing()
        );
    }
    // No program at all.
    let pack = zip_of(&[("engine.json", manifest.as_bytes()), ("bin/a.dll", b"MZ")]);
    let (install, outcome) = add_from(&pack).await;
    assert_eq!(outcome.unwrap_err().code, "bad_pack");
    assert!(install.listing().is_empty());

    // The tray's list is pack.toml's and the firewall rules' list.
    let toml = read(&repo_root().join("tools/engine-pack/pack.toml"));
    let start = toml.find("programs = [").unwrap();
    let block = &toml[start..start + toml[start..].find(']').unwrap()];
    let from_toml: Vec<String> = block
        .lines()
        .filter_map(|l| {
            let l = l.trim();
            l.strip_prefix('"')
                .and_then(|l| l.split('"').next())
                .map(str::to_owned)
        })
        .collect();
    assert_eq!(from_toml, ENGINE_PROGRAMS);
    let firewall = read(&repo_root().join("services/api/src/workers/firewall.rs"));
    let start = firewall.find("pub const ENGINE_PROGRAMS").unwrap();
    let block = &firewall[start..start + firewall[start..].find("];").unwrap()];
    let from_firewall: Vec<&str> = block
        .lines()
        .filter_map(|l| l.trim().strip_prefix('"').and_then(|l| l.split('"').next()))
        .collect();
    assert_eq!(from_firewall, ENGINE_PROGRAMS);
}

#[tokio::test]
async fn engine_pack_not_built_by_refab_is_refused() {
    let exe: (&str, &[u8]) = ("bin/aliceVision_meshing.exe", b"MZ");
    let other_name = engine_json("refab", "3.3.7").replace("\"alicevision\"", "\"meshroom\"");
    let other_dir = engine_json("refab", "3.3.7").replace("\"bin\"", "\"tools\"");
    for (what, manifest) in [
        ("official build", engine_json("alicevision", "3.3.7")),
        ("no build", engine_json("", "3.3.7")),
        ("another engine", other_name),
        ("no version", engine_json("refab", "")),
        ("odd version", engine_json("refab", "3.3.7; rm -rf")),
        ("programs elsewhere", other_dir),
        ("not JSON", "{".into()),
    ] {
        let pack = zip_of(&[("engine.json", manifest.as_bytes()), exe]);
        let (install, outcome) = add_from(&pack).await;
        let e = outcome.expect_err(what);
        assert_eq!(e.code, "bad_pack", "{what}: {e:?}");
        assert!(
            install.listing().is_empty(),
            "{what}: {:?}",
            install.listing()
        );
    }
    let pack = zip_of(&[exe]);
    let (install, outcome) = add_from(&pack).await;
    assert_eq!(outcome.unwrap_err().code, "bad_pack", "no engine.json");
    assert!(install.listing().is_empty());
}

#[test]
fn engine_pack_zip_entries_are_checked() {
    for bad in [
        "../engine.json",
        "bin/../../x.dll",
        "/etc/x",
        "C:/x.dll",
        "bin\\x.dll",
        "bin//x.dll",
        "./x",
        "bin/CON",
        "bin/nul.txt",
        "bin/x.",
        "bin/x ",
        "bin/a?b",
        "",
    ] {
        assert!(!unpack::name_ok(bad), "{bad:?}");
    }
    for good in [
        "engine.json",
        "bin/aliceVision_meshing.exe",
        "share/aliceVision/luts/x.cube",
        "licenses/LICENSE-MPL2.md",
        "bin/console.dll",
    ] {
        assert!(unpack::name_ok(good), "{good:?}");
    }

    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, bytes: Vec<u8>| {
        let p = dir.path().join(name);
        std::fs::write(&p, bytes).unwrap();
        p
    };
    let limits = unpack::Limits::default();
    // A link entry.
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.add_symlink("bin/link", "/etc/passwd", SimpleFileOptions::default())
        .unwrap();
    let link = write("link.zip", zip.finish().unwrap().into_inner());
    // A folder entry.
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.add_directory("bin/", SimpleFileOptions::default())
        .unwrap();
    let folder = write("folder.zip", zip.finish().unwrap().into_inner());
    // A name leaving the folder.
    let slip = write("slip.zip", zip_of(&[("../outside.txt", b"x")]));
    let not_zip = write("not.zip", b"not a zip".to_vec());
    for (what, archive) in [
        ("link", &link),
        ("folder", &folder),
        ("slip", &slip),
        ("not a zip", &not_zip),
    ] {
        let dest = dir.path().join(format!("out-{what}"));
        let e = unpack::unpack(archive, &dest, limits).expect_err(what);
        assert_eq!(e.code, "bad_pack", "{what}");
        assert!(
            !dest.exists(),
            "{what}: written before the headers were checked"
        );
    }
    assert!(!dir.path().join("outside.txt").exists());
    assert!(!dir.path().parent().unwrap().join("outside.txt").exists());

    // The limits: entries, and bytes counted as written.
    let many = write("many.zip", zip_of(&[("a", b"1"), ("b", b"2"), ("c", b"3")]));
    let e = unpack::unpack(
        &many,
        &dir.path().join("out-many"),
        unpack::Limits {
            entries: 2,
            bytes: 100,
        },
    )
    .unwrap_err();
    assert_eq!(e.code, "bad_pack");
    let big = write("big.zip", zip_of(&[("a", &[0u8; 4096][..]), ("b", b"x")]));
    let e = unpack::unpack(
        &big,
        &dir.path().join("out-big"),
        unpack::Limits {
            entries: 10,
            bytes: 4096,
        },
    )
    .unwrap_err();
    assert_eq!(e.code, "bad_pack");
    assert!(e.message.contains("more than"));
    // A good one unpacks.
    let good = write("good.zip", good_pack("3.3.7"));
    let out = dir.path().join("out-good");
    unpack::unpack(&good, &out, limits).unwrap();
    assert_eq!(check::check_pack(&out).unwrap(), "3.3.7");
}

// --- The move -----------------------------------------------------------------

fn staged(root: &Path, version: &str) -> PathBuf {
    let dir = root.join(format!(".staging-{version}"));
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    std::fs::write(dir.join("engine.json"), engine_json("refab", version)).unwrap();
    dir
}

#[test]
fn engine_pack_moves_into_place_atomically() {
    // An add: one rename; when it fails, no pack and the staging is intact.
    let install = Install::new();
    let engines = EnginesDir::new(install.path());
    std::fs::create_dir_all(engines.root()).unwrap();
    let staging = staged(engines.root(), "3.3.8");
    let mut renames = 0;
    let e = engines
        .put_in_place(&staging, &mut |_: &Path, _: &Path| {
            renames += 1;
            Err(std::io::Error::other("disk"))
        })
        .unwrap_err();
    assert_eq!(e.code, "io");
    assert_eq!(renames, 1);
    assert!(engines.installed().is_none());
    assert!(staging.is_dir());
    let mut renames = 0;
    let old = engines
        .put_in_place(&staging, &mut |a: &Path, b: &Path| {
            renames += 1;
            folder::rename(a, b)
        })
        .unwrap();
    assert_eq!(renames, 1, "an add is one rename");
    assert!(old.is_none());
    assert_eq!(engines.installed().unwrap().version, "3.3.8");
    assert!(!staging.exists());

    // An update whose second rename fails: the old pack is back in place.
    let staging = staged(engines.root(), "3.3.9");
    let mut n = 0;
    let e = engines
        .put_in_place(&staging, &mut |a: &Path, b: &Path| {
            n += 1;
            if n == 2 {
                Err(std::io::Error::other("in use"))
            } else {
                folder::rename(a, b)
            }
        })
        .unwrap_err();
    assert_eq!(e.code, "io");
    assert_eq!(engines.installed().unwrap().version, "3.3.8");
    assert!(staging.is_dir());
    // The first rename fails: nothing moved.
    let e = engines
        .put_in_place(&staging, &mut |_: &Path, _: &Path| {
            Err(std::io::Error::other("in use"))
        })
        .unwrap_err();
    assert_eq!(e.code, "io");
    assert_eq!(engines.installed().unwrap().version, "3.3.8");
    // It works: the new pack in place, the old one aside to delete.
    let old = engines
        .put_in_place(&staging, &mut folder::rename)
        .unwrap()
        .unwrap();
    assert_eq!(engines.installed().unwrap().version, "3.3.9");
    assert!(old.join("engine.json").is_file());
    assert!(
        old.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with(".old-")
    );
    // Leftovers go; the pack stays.
    std::fs::write(engines.root().join(".download-1.partial"), b"x").unwrap();
    engines.clean_leftovers().unwrap();
    assert_eq!(install.listing(), vec!["alicevision"]);
}

#[tokio::test]
async fn add_update_and_remove_from_a_release() {
    let install = Install::new();
    let v1 = good_pack("3.3.7");
    let (addr, _) = http_server(Serve::ok(&v1)).await;
    let engine = install.scan_engine(Some(built_in_for(&v1)), Some(addr));
    let status = engine.status();
    assert!(status.offered);
    assert_eq!(status.size, Some(v1.len() as u64));
    assert_eq!(
        status.file.as_deref(),
        Some(pack_file_name(APP_VERSION).as_str())
    );
    assert!(status.installed.is_none());
    assert!(!status.update_offered);

    // Add: held, moved, then the server reads the new manifest.
    let server = FakeServer::for_engines(&install.engines());
    let line = engine.run(Action::Add, Some(&server)).await.unwrap();
    assert_eq!(line, "The scan engine is added.");
    assert_eq!(server.calls(), vec!["hold", "reload"]);
    assert!(
        server.seen.lock().unwrap()[0]
            .as_ref()
            .unwrap()
            .contains("3.3.7")
    );
    assert_eq!(install.listing(), vec!["alicevision"]);
    let status = engine.status();
    let installed = status.installed.unwrap();
    assert_eq!(installed.version, "3.3.7");
    assert!(installed.from_this_build);
    assert!(!status.update_offered);
    assert!(status.last.unwrap().ok);
    let record: folder::Record = serde_json::from_slice(
        &std::fs::read(install.engines().join("alicevision/refab-pack.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(record.sha256, built_in_for(&v1).sha256);
    // Add again: already there.
    assert_eq!(
        engine
            .run(Action::Add, Some(&server))
            .await
            .unwrap_err()
            .code,
        "installed"
    );

    // A newer build offers another pack: Update.
    let v2 = good_pack("3.3.8");
    let (addr, _) = http_server(Serve::ok(&v2)).await;
    let engine = install.scan_engine(Some(built_in_for(&v2)), Some(addr));
    let status = engine.status();
    assert!(status.update_offered);
    assert!(!status.installed.unwrap().from_this_build);
    let server = FakeServer::for_engines(&install.engines());
    assert_eq!(
        engine.run(Action::Update, Some(&server)).await.unwrap(),
        "The scan engine is updated."
    );
    assert_eq!(install.listing(), vec!["alicevision"]);
    assert!(install.engine_json().unwrap().contains("3.3.8"));
    assert!(!engine.status().update_offered);

    // A pack copied by hand (no record) is offered an update too.
    std::fs::remove_file(install.engines().join("alicevision/refab-pack.json")).unwrap();
    assert!(engine.status().update_offered);

    // Remove: held, taken out, read again; nothing left.
    let server = FakeServer::for_engines(&install.engines());
    assert_eq!(
        engine.run(Action::Remove, Some(&server)).await.unwrap(),
        "The scan engine is removed."
    );
    assert_eq!(server.calls(), vec!["hold", "reload"]);
    assert_eq!(server.seen.lock().unwrap()[0], None);
    assert!(install.listing().is_empty());
    assert!(engine.status().installed.is_none());
    assert_eq!(
        engine
            .run(Action::Remove, Some(&server))
            .await
            .unwrap_err()
            .code,
        "not_installed"
    );
    assert_eq!(
        engine
            .run(Action::Update, Some(&server))
            .await
            .unwrap_err()
            .code,
        "not_installed"
    );

    // With the server down, nothing changes.
    let none: Option<&FakeServer> = None;
    let e = engine.run(Action::Add, none).await.unwrap_err();
    assert_eq!(e.code, "server_down");
    assert!(install.listing().is_empty());
}

#[tokio::test]
async fn engine_pack_never_changes_while_a_scan_runs() {
    let install = Install::new();
    install.put_pack("3.3.6");
    let before = install.engine_json();
    let pack = good_pack("3.3.7");
    let (addr, _) = http_server(Serve::ok(&pack)).await;
    let engine = install.scan_engine(Some(built_in_for(&pack)), Some(addr));
    let server = FakeServer {
        scan_running: true,
        ..FakeServer::for_engines(&install.engines())
    };
    for action in [Action::Update, Action::Remove] {
        let e = engine.run(action, Some(&server)).await.unwrap_err();
        assert_eq!(e.code, "scan_running", "{action:?}");
        assert_eq!(e.message, "A scan is running. Try again once it is done.");
        assert_eq!(install.engine_json(), before, "{action:?}");
        assert_eq!(install.listing(), vec!["alicevision"], "{action:?}");
    }
    // Asked for the hold, never moved or reloaded.
    assert_eq!(server.calls(), vec!["hold", "hold"]);
}

// --- The press, and nothing else reaches them -----------------------------------

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

#[tokio::test]
async fn add_remove_and_update_need_a_press() {
    for c in ["update_scan_engine", "remove_scan_engine"] {
        assert!(COMMANDS.contains(&c), "{c}");
        assert!(PRESS_COMMANDS.contains(&c), "{c} acts without a press");
    }
    // W-11: no `Add` button; the add starts on a need only
    // (`engine_downloads_on_first_need_only`).
    assert!(!COMMANDS.contains(&"add_scan_engine"));
    assert!(COMMANDS.contains(&"scan_engine"));
    assert!(
        !PRESS_COMMANDS.contains(&"scan_engine"),
        "the read needs none"
    );

    // Each command checks its own press first, then starts its own action
    // with the running server's client; nothing else calls an action.
    let shell = read(&manifest_dir().join("src/shell/mod.rs"));
    for (c, action) in [
        ("update_scan_engine", "Action::Update"),
        ("remove_scan_engine", "Action::Remove"),
    ] {
        let start = shell
            .find(&format!("async fn {c}("))
            .unwrap_or_else(|| panic!("no command {c}"));
        let body = &shell[start..start + shell[start..].find("\n}\n").unwrap()];
        let check = body
            .find(&format!("pressed(&guard, \"{c}\", activation.as_ref())?"))
            .unwrap_or_else(|| panic!("{c} does not check its own press"));
        let acts = body.find(".start(").expect("starts the action");
        assert!(check < acts, "{c} acts before its press");
        assert!(body.contains(action), "{c} starts another action");
        assert_eq!(shell.matches(action).count(), 1, "{action} elsewhere");
    }
    assert_eq!(shell.matches(".start(Action::").count(), 2);
    assert!(
        !shell.contains("Action::Add"),
        "the shell never adds by itself"
    );
    // The one add without a press is the need's, in the engine module.
    let module = read(&manifest_dir().join("src/engine_pack/mod.rs"));
    assert_eq!(module.matches("self.run(Action::Add").count(), 1);

    // No window route reaches the server's hold or reload, whatever the
    // method, even with a press; they are not in the gateway's list.
    for r in ROUTES {
        assert!(
            !r.pattern.starts_with("/v1/compute/engine"),
            "{} {} is a window route",
            r.method,
            r.pattern
        );
    }
    let client = TrayClient::new(&refab_bridge::channel::Ready {
        loopback: "127.0.0.1:9".parse().unwrap(),
        lan: None,
        cert_fingerprint: "0".repeat(64),
        tray_credential: Secret::new("rft.test".to_owned()),
        token_keys: TokenKeySet { keys: vec![] },
    });
    let guard = ActivationGuard::new();
    for path in ["/v1/compute/engine/hold", "/v1/compute/engine/reload"] {
        for method in ["POST", "PUT", "DELETE", "GET"] {
            let press = Activation {
                trusted: true,
                at_ms: now_ms(),
                nonce: format!("engine-press-{method}-{}", path.len()),
            };
            let req = WindowRequest {
                method: method.into(),
                path: path.into(),
                body: Some("{}".into()),
            };
            let e = forward(Some(&client), &guard, &req, Some(&press))
                .await
                .unwrap_err();
            assert_eq!(e.code, "not_allowed", "{method} {path}");
        }
    }

    // The server's own routes are the tray's (a phone `tray_only`, an agent
    // `human_only`): services/api/src/workers/engine_tests.rs.
    let routes = read(&repo_root().join("services/api/src/workers/http.rs"));
    for name in ["engine_hold", "engine_reload"] {
        let start = routes.find(&format!("async fn {name}(")).unwrap();
        let body = &routes[start..start + routes[start..].find("\n}\n").unwrap()];
        assert!(body.contains("person: Person"), "{name}");
        assert!(body.contains("tray_only(&app, &person"), "{name}");
    }
}

#[tokio::test]
async fn development_build_offers_no_download() {
    // No values (or empty ones from a dry run): none offered.
    assert_eq!(BuiltIn::from_values(None, None, None, "0.1.0"), Ok(None));
    assert_eq!(
        BuiltIn::from_values(Some(""), Some(" "), Some(""), "0.1.0"),
        Ok(None)
    );
    // Some but not all: the build fails (build.rs), and none is taken.
    assert!(
        BuiltIn::from_values(Some("Refab_0.1.0_engine-pack.zip"), None, None, "0.1.0").is_err()
    );
    // This test build has none (CI and development builds set no value).
    if option_env!("REFAB_ENGINE_PACK_FILE").is_none_or(str::is_empty) {
        assert_eq!(BuiltIn::from_build(), None);
        let engine = ScanEngine::for_install(Path::new("/nonexistent/install"));
        assert_eq!(engine.url(), "");
        assert!(!engine.status().offered);
    }
    let build = read(&manifest_dir().join("build.rs"));
    for var in [
        "REFAB_ENGINE_PACK_FILE",
        "REFAB_ENGINE_PACK_SIZE",
        "REFAB_ENGINE_PACK_SHA256",
    ] {
        assert!(build.contains(var), "build.rs does not watch {var}");
    }
    assert!(build.contains("rerun-if-env-changed={var}"));

    let install = Install::new();
    let engine = install.scan_engine(None, None);
    let status = engine.status();
    assert!(!status.offered);
    assert!(status.file.is_none() && status.size.is_none());
    assert!(!status.update_offered);
    let server = FakeServer::default();
    for action in [Action::Add, Action::Update] {
        let e = engine.run(action, Some(&server)).await.unwrap_err();
        assert_eq!(e.code, "not_offered", "{action:?}: {e:?}");
    }
    assert!(server.calls().is_empty());
    assert!(install.listing().is_empty());
    // A pack copied by hand can still be removed; no update is offered.
    install.put_pack("3.3.6");
    let status = engine.status();
    assert_eq!(status.installed.unwrap().version, "3.3.6");
    assert!(!status.update_offered);
    assert_eq!(
        engine
            .run(Action::Update, Some(&server))
            .await
            .unwrap_err()
            .code,
        "not_offered"
    );
    engine.run(Action::Remove, Some(&server)).await.unwrap();
    assert!(install.listing().is_empty());
}

#[test]
fn uninstall_removes_the_engines_folder_but_not_on_update() {
    let hooks = read(&manifest_dir().join("windows/hooks.nsh"));
    let start = hooks.find("!macro NSIS_HOOK_POSTUNINSTALL").unwrap();
    let body = &hooks[start..start + hooks[start..].find("!macroend").unwrap()];
    let remove = body
        .find("RMDir /r \"$INSTDIR\\engines\"")
        .expect("uninstall removes engines\\");
    let guard = body.find("${If} $UpdateMode <> 1").unwrap();
    let end_if = guard + body[guard..].find("${EndIf}").unwrap();
    assert!(guard < remove && remove < end_if, "{body}");
    // The data folder is never named in a removal.
    assert!(!hooks.contains("RMDir /r \"$LOCALAPPDATA"));
}

/// W-11 (ADR-0060 item 3): the engine downloads by itself on a need only
/// (reading the status starts nothing), once per want, with its progress
/// and end reported for whoever asked; never when installed or when the
/// build offers none.
#[tokio::test]
async fn engine_downloads_on_first_need_only() {
    let install = Install::new();
    let pack = good_pack("3.3.7");
    let (addr, hits) = http_server(Serve::ok(&pack)).await;
    let engine = install.scan_engine(Some(built_in_for(&pack)), Some(addr));
    let server = FakeServer::for_engines(&install.engines());

    // No need: nothing.
    for _ in 0..3 {
        assert!(engine.add_if_wanted(&server).await.is_none());
        engine.status();
    }
    assert_eq!(hits.load(Ordering::SeqCst), 0);
    assert!(server.calls().is_empty());

    // A need: added, the same checked add as the press.
    *server.wanted.lock().unwrap() = true;
    let outcome = engine.add_if_wanted(&server).await.expect("started");
    assert_eq!(outcome.unwrap(), "The scan engine is added.");
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    assert_eq!(server.calls(), vec!["hold", "reload"]);
    assert!(install.engine_json().unwrap().contains("3.3.7"));
    let reports = server.reports.lock().unwrap().clone();
    assert_eq!(reports.last().unwrap()["step"], "done", "{reports:?}");
    assert!(!*server.wanted.lock().unwrap(), "the end clears the want");

    // Installed: a new want downloads nothing.
    *server.wanted.lock().unwrap() = true;
    assert!(engine.add_if_wanted(&server).await.is_none());
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    // A failed download is reported and waits for the next need.
    let install = Install::new();
    let (addr, _) = http_server(Serve {
        cut_after: Some(10),
        ..Serve::ok(&pack)
    })
    .await;
    let engine = install.scan_engine(Some(built_in_for(&pack)), Some(addr));
    let server = FakeServer::for_engines(&install.engines());
    *server.wanted.lock().unwrap() = true;
    assert!(engine.add_if_wanted(&server).await.unwrap().is_err());
    let reports = server.reports.lock().unwrap().clone();
    assert_eq!(reports.last().unwrap()["step"], "failed", "{reports:?}");
    assert!(
        engine.add_if_wanted(&server).await.is_none(),
        "once per want"
    );
    assert!(install.listing().is_empty());

    // A development build offers none: never.
    let install = Install::new();
    let engine = install.scan_engine(None, None);
    let server = FakeServer::default();
    *server.wanted.lock().unwrap() = true;
    assert!(engine.add_if_wanted(&server).await.is_none());
}
