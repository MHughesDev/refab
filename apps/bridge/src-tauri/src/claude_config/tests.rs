//! The merge into Claude's settings files (W-08), on real-shaped files.

use std::fs;

use super::*;

const EXE: &str = r"C:\Users\ada\AppData\Local\Refab\refab-api.exe";

fn entry() -> Entry {
    Entry {
        exe: EXE.into(),
        env: Vec::new(),
    }
}

/// A `.claude.json` as Claude Code writes it: many keys, nested projects,
/// another user-scope server, numbers and nulls.
const CLAUDE_CODE: &str = r#"{
  "numStartups": 42,
  "theme": "dark",
  "userID": "abc123",
  "projects": {
    "C:\\work\\zeta": {
      "allowedTools": [],
      "mcpServers": {},
      "lastCost": 0.25,
      "zeta": null,
      "alpha": true
    }
  },
  "mcpServers": {
    "weather": {
      "type": "stdio",
      "command": "C:\\tools\\weather.exe",
      "args": ["--units", "metric"],
      "env": {"Z_KEY": "1", "A_KEY": "2"}
    }
  },
  "autoUpdates": false
}
"#;

const CLAUDE_DESKTOP: &str = r#"{
  "globalShortcut": "Ctrl+Space",
  "mcpServers": {
    "filesystem": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-filesystem", "C:\\Users\\ada\\Desktop"]
    }
  }
}"#;

fn keys(j: &Json) -> Vec<String> {
    match j {
        Json::Object(m) => m.iter().map(|(k, _)| k.clone()).collect(),
        _ => panic!("not an object"),
    }
}

/// Every member except `mcpServers.refab`, as it was.
fn without_refab(j: &Json) -> Json {
    let Json::Object(root) = j else {
        panic!("not an object")
    };
    Json::Object(
        root.iter()
            .map(|(k, v)| match (k.as_str(), v) {
                ("mcpServers", Json::Object(s)) => (
                    k.clone(),
                    Json::Object(s.iter().filter(|(n, _)| n != "refab").cloned().collect()),
                ),
                _ => (k.clone(), v.clone()),
            })
            .collect(),
    )
}

#[test]
fn merge_keeps_other_servers_and_keys_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let code = dir.path().join(".claude.json");
    fs::write(&code, CLAUDE_CODE).unwrap();
    assert_eq!(
        register(&code, App::ClaudeCode, &entry()),
        Change::Connected
    );

    let before = Json::parse(CLAUDE_CODE).unwrap();
    let after = Json::parse(&fs::read_to_string(&code).unwrap()).unwrap();
    // The same keys in the same order at the top and deep inside.
    assert_eq!(keys(&after), keys(&before));
    assert_eq!(
        keys(after.get("projects").unwrap().get(r"C:\work\zeta").unwrap()),
        ["allowedTools", "mcpServers", "lastCost", "zeta", "alpha"]
    );
    assert_eq!(
        keys(
            after
                .get("mcpServers")
                .unwrap()
                .get("weather")
                .unwrap()
                .get("env")
                .unwrap()
        ),
        ["Z_KEY", "A_KEY"]
    );
    assert_eq!(without_refab(&after), before);
    // Refab's entry, exactly, after the others.
    assert_eq!(keys(after.get("mcpServers").unwrap()), ["weather", "refab"]);
    let refab = after.get("mcpServers").unwrap().get("refab").unwrap();
    let as_value: serde_json::Value = serde_json::to_value(refab).unwrap();
    assert_eq!(
        as_value,
        serde_json::json!({"type": "stdio", "command": EXE, "args": ["mcp", "--local-grant"]})
    );
    assert_eq!(keys(refab), ["type", "command", "args"]);

    // Claude Desktop: no `type`; the port goes in `env` when it is not 47100.
    let desktop = dir.path().join("claude_desktop_config.json");
    fs::write(&desktop, CLAUDE_DESKTOP).unwrap();
    let off_port = Entry {
        exe: EXE.into(),
        env: vec![("REFAB_LISTEN_ADDR".into(), "127.0.0.1:47200".into())],
    };
    assert_eq!(
        register(&desktop, App::ClaudeDesktop, &off_port),
        Change::Connected
    );
    let after: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&desktop).unwrap()).unwrap();
    assert_eq!(after["globalShortcut"], "Ctrl+Space");
    assert_eq!(
        after["mcpServers"]["filesystem"]["args"][2],
        r"C:\Users\ada\Desktop"
    );
    assert_eq!(
        after["mcpServers"]["refab"],
        serde_json::json!({"command": EXE, "args": ["mcp", "--local-grant"], "env": {"REFAB_LISTEN_ADDR": "127.0.0.1:47200"}})
    );

    // A file with no `mcpServers` gets one; a missing file is created.
    let bare = dir.path().join("bare.json");
    fs::write(&bare, "{\"a\": 1}").unwrap();
    assert_eq!(
        register(&bare, App::ClaudeDesktop, &entry()),
        Change::Connected
    );
    let after = Json::parse(&fs::read_to_string(&bare).unwrap()).unwrap();
    assert_eq!(keys(&after), ["a", "mcpServers"]);
    let missing = dir.path().join("new.json");
    assert_eq!(
        register(&missing, App::ClaudeDesktop, &entry()),
        Change::Connected
    );
    assert!(!dir.path().join("new.json.refab-backup").exists());
}

#[test]
fn merge_is_idempotent_and_updates_a_moved_install() {
    let dir = tempfile::tempdir().unwrap();
    let code = dir.path().join(".claude.json");
    fs::write(&code, CLAUDE_CODE).unwrap();
    assert_eq!(
        register(&code, App::ClaudeCode, &entry()),
        Change::Connected
    );
    let once = fs::read(&code).unwrap();
    assert_eq!(
        register(&code, App::ClaudeCode, &entry()),
        Change::AlreadyConnected
    );
    assert_eq!(fs::read(&code).unwrap(), once);

    // Refab's own entry from another install folder is updated in place.
    let moved = Entry {
        exe: r"D:\Apps\Refab\REFAB-API.EXE".into(),
        env: Vec::new(),
    };
    assert_eq!(register(&code, App::ClaudeCode, &moved), Change::Connected);
    let after: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&code).unwrap()).unwrap();
    assert_eq!(
        after["mcpServers"]["refab"]["command"],
        r"D:\Apps\Refab\REFAB-API.EXE"
    );
}

#[test]
fn merge_refuses_a_foreign_refab_entry() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("claude_desktop_config.json");
    for foreign in [
        // Another program called refab.
        r#"{"mcpServers": {"refab": {"command": "C:\\other\\refab.exe", "args": ["mcp", "--local-grant"]}}}"#,
        // The person's own set-up from Phones & agents, with its token.
        r#"{"mcpServers": {"refab": {"command": "C:\\Refab\\refab-api.exe", "args": ["mcp"], "env": {"REFAB_AGENT_TOKEN": "rfa.agt_1.abc"}}}}"#,
        // Not an object at all.
        r#"{"mcpServers": {"refab": "something"}}"#,
    ] {
        fs::write(&path, foreign).unwrap();
        assert_eq!(
            register(&path, App::ClaudeDesktop, &entry()),
            Change::Taken,
            "{foreign}"
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), foreign);
        assert_eq!(unregister(&path, Some(EXE)), Change::Taken, "{foreign}");
        assert_eq!(fs::read_to_string(&path).unwrap(), foreign);
    }
    assert!(!path.with_extension("json.refab-backup").exists());
}

#[test]
fn merge_leaves_an_unparsable_file_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(".claude.json");
    for bad in [
        "{\"mcpServers\": {",
        "[1, 2]",
        "\"text\"",
        "{\"mcpServers\": []}",
        "{\"mcpServers\": {}} trailing",
    ] {
        fs::write(&path, bad).unwrap();
        assert_eq!(
            register(&path, App::ClaudeCode, &entry()),
            Change::Unparsable,
            "{bad}"
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), bad);
        assert_eq!(unregister(&path, Some(EXE)), Change::Unparsable, "{bad}");
        assert_eq!(fs::read_to_string(&path).unwrap(), bad);
    }
    fs::write(&path, [0xff, 0xfe, 0x00]).unwrap();
    assert_eq!(
        register(&path, App::ClaudeCode, &entry()),
        Change::Unparsable
    );
    assert_eq!(fs::read(&path).unwrap(), [0xff, 0xfe, 0x00]);
    let leftovers: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(leftovers, [std::ffi::OsString::from(".claude.json")]);

    // A byte-order mark is read and kept.
    fs::write(&path, format!("\u{feff}{CLAUDE_DESKTOP}")).unwrap();
    assert_eq!(
        register(&path, App::ClaudeCode, &entry()),
        Change::Connected
    );
    assert!(fs::read_to_string(&path).unwrap().starts_with('\u{feff}'));
}

#[test]
fn merge_writes_the_backup_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(".claude.json");
    let backup = dir.path().join(".claude.json.refab-backup");
    fs::write(&path, CLAUDE_CODE).unwrap();
    assert_eq!(
        register(&path, App::ClaudeCode, &entry()),
        Change::Connected
    );
    assert_eq!(fs::read_to_string(&backup).unwrap(), CLAUDE_CODE);
    // Later changes keep the first backup.
    assert_eq!(unregister(&path, Some(EXE)), Change::Removed);
    assert_eq!(
        register(&path, App::ClaudeCode, &entry()),
        Change::Connected
    );
    assert_eq!(fs::read_to_string(&backup).unwrap(), CLAUDE_CODE);
}

#[test]
fn merge_is_atomic() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(".claude.json");
    fs::write(&path, CLAUDE_CODE).unwrap();
    // The temporary file cannot be written (a folder is in its place): the
    // file is untouched and the failure is reported.
    fs::create_dir(dir.path().join(".claude.json.refab-tmp")).unwrap();
    assert!(matches!(
        register(&path, App::ClaudeCode, &entry()),
        Change::Failed(_)
    ));
    assert_eq!(fs::read_to_string(&path).unwrap(), CLAUDE_CODE);
    fs::remove_dir(dir.path().join(".claude.json.refab-tmp")).unwrap();
    // A good write leaves no temporary file behind.
    assert_eq!(
        register(&path, App::ClaudeCode, &entry()),
        Change::Connected
    );
    assert!(!dir.path().join(".claude.json.refab-tmp").exists());
    Json::parse(&fs::read_to_string(&path).unwrap()).unwrap();
}

#[test]
fn switch_off_removes_only_refabs_entry() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(".claude.json");
    fs::write(&path, CLAUDE_CODE).unwrap();
    assert_eq!(
        register(&path, App::ClaudeCode, &entry()),
        Change::Connected
    );
    assert_eq!(unregister(&path, Some(EXE)), Change::Removed);
    let after = Json::parse(&fs::read_to_string(&path).unwrap()).unwrap();
    // Every other key and its order, as it was (re-indented only).
    assert_eq!(after, Json::parse(CLAUDE_CODE).unwrap());
    assert_eq!(unregister(&path, Some(EXE)), Change::NotThere);
    assert_eq!(
        unregister(&dir.path().join("absent.json"), Some(EXE)),
        Change::NotThere
    );
}

#[test]
fn no_token_in_the_entry() {
    let e = Entry {
        exe: EXE.into(),
        env: vec![
            ("REFAB_LISTEN_ADDR".into(), "127.0.0.1:47200".into()),
            ("REFAB_DATA_DIR".into(), r"D:\Refab Data".into()),
        ],
    };
    for app in [App::ClaudeCode, App::ClaudeDesktop] {
        let text = e.json(app).to_pretty();
        assert!(!text.contains("REFAB_AGENT_TOKEN"), "{text}");
        assert!(!text.contains("rfa."), "{text}");
        assert!(is_refabs(&e.json(app), None));
    }
}
