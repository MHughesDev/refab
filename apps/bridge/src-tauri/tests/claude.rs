//! Claude on this PC (W-08; ADR-0057; `desktop-app.md`, "Claude on this
//! PC"): the installer's choice applied at start, the switch, Revoke, and
//! Refab's entry in Claude Code's and Claude Desktop's settings files,
//! against the fake server and real-shaped files in a temporary home.

mod support;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use refab_bridge::claude::{self, CHOICE_FILE, ClaudeHome, ClaudeStatus};
use refab_bridge::settings::SettingsStore;
use refab_bridge::window::{COMMANDS, PRESS_COMMANDS};
use refab_bridge::{Host, HostConfig, host::NoNotifier};
use serde_json::Value;
use support::*;

const CLAUDE_CODE: &str = r#"{
  "numStartups": 7,
  "projects": {"C:\\work": {"allowedTools": [], "mcpServers": {}}},
  "mcpServers": {"weather": {"type": "stdio", "command": "weather.exe", "args": []}},
  "zLast": true
}"#;

struct Home {
    _dir: tempfile::TempDir,
    home: ClaudeHome,
    code: PathBuf,
    desktop: PathBuf,
}

/// A home where Claude Code (a `.claude.json` with another server) and
/// Claude Desktop (its folder, no file yet) are installed.
fn claude_home() -> Home {
    let dir = tempfile::tempdir().unwrap();
    let user = dir.path().join("user");
    let roaming = dir.path().join("roaming");
    let local = dir.path().join("local");
    for d in [&user, &roaming.join("Claude"), &local] {
        std::fs::create_dir_all(d).unwrap();
    }
    let code = user.join(".claude.json");
    std::fs::write(&code, CLAUDE_CODE).unwrap();
    let desktop = roaming.join("Claude").join("claude_desktop_config.json");
    Home {
        home: ClaudeHome {
            user_profile: Some(user),
            app_data: Some(roaming),
            local_app_data: Some(local),
        },
        code,
        desktop,
        _dir: dir,
    }
}

async fn start(data: &Path, home: &ClaudeHome) -> Host {
    let mut config = HostConfig::for_install(data, fake_server());
    config.listen_addr = SocketAddr::from(([127, 0, 0, 1], 0));
    config.timing = fast();
    config.claude_home = home.clone();
    Host::start(config, Arc::new(NoNotifier)).await.unwrap()
}

async fn wait_for(host: &Host, what: impl Fn(&ClaudeStatus) -> bool) -> ClaudeStatus {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let now = claude::status(host);
        if what(&now) {
            return now;
        }
        assert!(tokio::time::Instant::now() < deadline, "{now:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn json(path: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn created(data: &Path) -> usize {
    log(data)
        .iter()
        .filter(|l| *l == "local-grant created")
        .count()
}

/// No token (and nothing shaped like one) in any file Refab wrote or kept.
fn assert_no_token(dirs: &[&Path]) {
    for dir in dirs {
        for entry in walk(dir) {
            let bytes = std::fs::read(&entry).unwrap_or_default();
            let text = String::from_utf8_lossy(&bytes);
            assert!(!text.contains("rfa."), "{}: {text}", entry.display());
            assert!(
                !text.contains("REFAB_AGENT_TOKEN"),
                "{}: {text}",
                entry.display()
            );
        }
    }
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(walk(&p));
            } else {
                out.push(p);
            }
        }
    }
    out
}

/// Until the start-up sync has run, the status says so (`synced: false`),
/// so the window shows "checking", never "off" (seen on the first run).
#[test]
fn status_is_not_synced_before_the_first_sync() {
    let status = ClaudeStatus::default();
    assert!(!status.synced);
    assert!(!status.on);
}

/// The installer's choice is read once, kept as pending and deleted.
#[test]
fn installer_choice_is_read_once_and_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let settings = SettingsStore::open(dir.path().join("tray.json"));
    claude::take_installer_choice(dir.path(), &settings);
    assert_eq!(settings.get().claude_pending, None);

    for (text, want) in [("on\r\n", Some(true)), ("off", Some(false))] {
        std::fs::write(dir.path().join(CHOICE_FILE), text).unwrap();
        claude::take_installer_choice(dir.path(), &settings);
        assert_eq!(settings.get().claude_pending, want, "{text}");
        assert!(!dir.path().join(CHOICE_FILE).exists());
    }
    // Anything else is ignored, and deleted.
    std::fs::write(dir.path().join(CHOICE_FILE), "yes please").unwrap();
    claude::take_installer_choice(dir.path(), &settings);
    assert_eq!(settings.get().claude_pending, Some(false));
    assert!(!dir.path().join(CHOICE_FILE).exists());
}

/// The installer's `on`: one grant, made once, however often the server
/// starts; Refab's entry merged into both apps' files with no token; the
/// switch off removes only Refab's entries; Revoke does the same.
#[tokio::test]
async fn installer_choice_creates_the_grant_once_and_registers() {
    let data = tempfile::tempdir().unwrap();
    let h = claude_home();
    std::fs::create_dir_all(data.path().join("bridge")).unwrap();
    std::fs::write(
        data.path().join("bridge").join("tray.json"),
        r#"{"claude_pending": true}"#,
    )
    .unwrap();
    let host = start(data.path(), &h.home).await;
    generation(host.supervisor(), 1).await;
    let status = wait_for(&host, |s| {
        s.synced && s.on && s.apps.iter().all(|a| a.outcome == "connected")
    })
    .await;
    assert_eq!(status.apps.len(), 2, "{status:?}");
    assert!(status.agent_id.is_some());
    assert_eq!(created(data.path()), 1);

    let code = json(&h.code);
    let exe = fake_server().to_string_lossy().into_owned();
    assert_eq!(code["mcpServers"]["refab"]["type"], "stdio");
    assert_eq!(code["mcpServers"]["refab"]["command"], exe.as_str());
    assert_eq!(
        code["mcpServers"]["refab"]["args"],
        serde_json::json!(["mcp", "--local-grant"])
    );
    assert_eq!(code["mcpServers"]["weather"]["command"], "weather.exe");
    assert_eq!(code["numStartups"], 7);
    let desktop = json(&h.desktop);
    assert_eq!(desktop["mcpServers"]["refab"]["command"], exe.as_str());
    assert!(desktop["mcpServers"]["refab"].get("type").is_none());
    let settings = SettingsStore::open(data.path().join("bridge").join("tray.json")).get();
    assert!(settings.claude_on_this_pc);
    assert_eq!(settings.claude_pending, None);

    // A restart of the server: no second grant; the entry is merged again
    // (here the test server's port changed, so only that is new).
    let port_of = |v: &Value| v["mcpServers"]["refab"]["env"]["REFAB_LISTEN_ADDR"].clone();
    let without_port = |mut v: Value| {
        v["mcpServers"]["refab"]["env"]["REFAB_LISTEN_ADDR"] = Value::Null;
        v
    };
    let before = json(&h.code);
    host.supervisor()
        .request(refab_bridge::supervisor::Change::Restart)
        .await;
    let second = generation(host.supervisor(), 2).await;
    let want = Value::String(format!("127.0.0.1:{}", second.ready.loopback.port()));
    let deadline = tokio::time::Instant::now() + WAIT;
    while port_of(&json(&h.code)) != want {
        assert!(tokio::time::Instant::now() < deadline, "not merged again");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(created(data.path()), 1);
    assert_eq!(without_port(json(&h.code)), without_port(before));

    // The switch off: the grant goes, and only Refab's entries.
    let off = refab_bridge::commands::set_claude_on_this_pc(&host, false)
        .await
        .unwrap();
    assert!(!off.on);
    assert!(off.apps.iter().all(|a| a.outcome == "off"), "{off:?}");
    assert!(log(data.path()).iter().any(|l| l == "local-grant deleted"));
    let code = json(&h.code);
    assert!(code["mcpServers"].get("refab").is_none());
    assert_eq!(code["mcpServers"]["weather"]["command"], "weather.exe");
    assert!(json(&h.desktop)["mcpServers"].get("refab").is_none());

    // On again, then Revoke in the grants list: off, entries gone.
    let on = refab_bridge::commands::set_claude_on_this_pc(&host, true)
        .await
        .unwrap();
    assert!(on.on);
    assert!(json(&h.code)["mcpServers"].get("refab").is_some());
    let id = on.agent_id.clone().unwrap();
    refab_bridge::commands::revoke_grant(&host, &id)
        .await
        .unwrap();
    let after = claude::status(&host);
    assert!(!after.on, "{after:?}");
    assert!(json(&h.code)["mcpServers"].get("refab").is_none());
    assert!(
        !SettingsStore::open(data.path().join("bridge").join("tray.json"))
            .get()
            .claude_on_this_pc
    );

    // No token in Claude's files, their backups, tray.json or the logs.
    assert_no_token(&[data.path(), h._dir.path()]);
    host.shutdown().await;
}

/// Off (never turned on): nothing in Claude's files is touched; a Claude
/// app not installed is reported as not found.
#[tokio::test]
async fn off_touches_nothing() {
    let data = tempfile::tempdir().unwrap();
    let h = claude_home();
    std::fs::remove_dir(h.desktop.parent().unwrap()).unwrap();
    let host = start(data.path(), &h.home).await;
    generation(host.supervisor(), 1).await;
    let status = wait_for(&host, |s| s.synced).await;
    assert!(!status.on);
    assert!(!status.apps.is_empty(), "{status:?}");
    let desktop = status
        .apps
        .iter()
        .find(|a| a.app == refab_bridge::claude_config::App::ClaudeDesktop)
        .unwrap();
    assert_eq!(desktop.outcome, "not_found");
    assert_eq!(std::fs::read_to_string(&h.code).unwrap(), CLAUDE_CODE);
    assert!(!h.code.with_extension("json.refab-backup").exists());
    assert_eq!(created(data.path()), 0);
    host.shutdown().await;
}

/// The switch and its status are tray-only and human-only (rule 6): a read
/// and a press of the window's own; no window route reaches the local
/// grant; no tool name mentions it.
#[test]
fn the_switch_is_tray_only_and_human_only() {
    assert!(COMMANDS.contains(&"claude_on_this_pc"));
    assert!(!PRESS_COMMANDS.contains(&"claude_on_this_pc"));
    assert!(COMMANDS.contains(&"set_claude_on_this_pc"));
    assert!(PRESS_COMMANDS.contains(&"set_claude_on_this_pc"));
    for method in ["GET", "POST", "DELETE"] {
        assert!(
            refab_bridge::window::routes::find(method, "/v1/grants/local").is_none(),
            "{method} /v1/grants/local is a window route"
        );
    }
    // The shell checks the press before anything else.
    let shell =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/shell/mod.rs"))
            .unwrap()
            .replace("\r\n", "\n");
    let start = shell.find("async fn set_claude_on_this_pc(").unwrap();
    let body = &shell[start..start + shell[start..].find("\n}\n").unwrap()];
    let pressed = body
        .find("pressed(&guard, \"set_claude_on_this_pc\"")
        .unwrap();
    let acts = body.find("commands::set_claude_on_this_pc").unwrap();
    assert!(pressed < acts);
}

/// W-11 (ADR-0060 item 10): a silent install (`/S`, no finish page) writes
/// the choice `on`, the checkbox's default; an update writes nothing.
#[test]
fn silent_install_connects_claude_on_this_pc() {
    let hooks = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("windows/hooks.nsh"),
    )
    .unwrap()
    .replace("\r\n", "\n");
    let post = hooks.find("!macro NSIS_HOOK_POSTINSTALL").unwrap();
    let body = &hooks[post..post + hooks[post..].find("!macroend").unwrap()];
    let silent = body.find("${If} ${Silent}").expect("only a silent install");
    let not_update = body
        .find("${AndIf} $UpdateMode <> 1")
        .expect("never an update");
    let open = body
        .find(r#"FileOpen $0 "$INSTDIR\${REFAB_CLAUDE_CHOICE}" w"#)
        .expect("the choice file the tray reads");
    let write = body.find(r#"FileWrite $0 "on""#).expect("writes on");
    assert!(
        silent < not_update && not_update < open && open < write,
        "{body}"
    );
    assert!(!body.contains(r#"FileWrite $0 "off""#));
    assert!(hooks.contains(&format!("!define REFAB_CLAUDE_CHOICE \"{CHOICE_FILE}\"")));
    // The tray applies it as the finish page's `on`.
    let dir = tempfile::tempdir().unwrap();
    let settings = SettingsStore::open(dir.path().join("tray.json"));
    std::fs::write(dir.path().join(CHOICE_FILE), "on").unwrap();
    claude::take_installer_choice(dir.path(), &settings);
    assert_eq!(settings.get().claude_pending, Some(true));
}
