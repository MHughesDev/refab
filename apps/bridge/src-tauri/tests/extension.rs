//! `Add to Claude Desktop` (W-07; ADR-0038; `desktop-app.md`, "Add to
//! Claude Desktop"): the `.mcpb` file holds no secret, Claude Desktop's
//! substitution of the token the person enters starts the stdio launcher
//! with it, and the command is the tray's own, behind a press.

mod support;

use std::collections::BTreeMap;
use std::io::{Read as _, Write};
use std::net::SocketAddr;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};

use refab_bridge::channel::Ready;
use refab_bridge::http::TrayClient;
use refab_bridge::window::desk::InstallInfo;
use refab_bridge::window::extension::{
    self, FILE_NAME, TOKEN_KEY, TOKEN_REFERENCE, add_to_claude_desktop,
};
use refab_bridge::window::routes::ROUTES;
use refab_bridge::window::{COMMANDS, PRESS_COMMANDS};
use refab_bridge_core::protocol::{Secret, TokenKeySet};
use serde_json::{Value, json};
use support::fake_server;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

const CREDENTIAL: &str = "rft.0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
/// The token the server makes for the new grant.
const MINTED: &str = "rfa.MINTEDtokenNEVERinTHEfile0123456789abcdefghijklmnop";

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// What the stand-in server saw: each request line, its `Authorization`
/// and its body.
#[derive(Clone, Default)]
struct Recorder(Arc<Mutex<Vec<Seen>>>);

/// A request line, its `Authorization` and its body.
type Seen = (String, Option<String>, String);

impl Recorder {
    fn requests(&self) -> Vec<Seen> {
        self.0.lock().unwrap().clone()
    }
}

/// A stand-in for the server on 127.0.0.1: `POST /v1/grants` makes a grant
/// (or refuses it when `refuse_grants`), `POST /v1/mcp` answers the
/// JSON-RPC request it got.
async fn stand_in(refuse_grants: bool) -> (SocketAddr, Recorder) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let rec = Recorder::default();
    let seen = rec.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let seen = seen.clone();
            tokio::spawn(async move {
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    if socket.read(&mut byte).await.unwrap_or(0) == 0 {
                        return;
                    }
                    head.push(byte[0]);
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                let mut lines = head.split("\r\n");
                let line = lines.next().unwrap_or_default().to_owned();
                let (mut auth, mut length) = (None, 0usize);
                for l in lines {
                    if let Some((n, v)) = l.split_once(':') {
                        match n.trim().to_ascii_lowercase().as_str() {
                            "authorization" => auth = Some(v.trim().to_owned()),
                            "content-length" => length = v.trim().parse().unwrap_or(0),
                            _ => {}
                        }
                    }
                }
                let mut body = vec![0u8; length];
                let _ = socket.read_exact(&mut body).await;
                let body = String::from_utf8_lossy(&body).into_owned();
                seen.0
                    .lock()
                    .unwrap()
                    .push((line.clone(), auth.clone(), body.clone()));
                let (status, answer) = if line.starts_with("POST /v1/grants ") {
                    if refuse_grants {
                        (
                            "422 Unprocessable Entity",
                            json!({"error": {"code": "bad_scopes", "message": "Choose at least one scope."}}),
                        )
                    } else {
                        let asked: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                        (
                            "201 Created",
                            json!({
                                "grant": {
                                    "agent_id": "agt_01JD7X8K3M5N6P7Q8R9S0T1V2W",
                                    "name": asked["name"], "scopes": asked["scopes"],
                                    "printers": asked["printers"], "revoked": false,
                                    "suspended": false, "kind": "mcp",
                                },
                                "token": MINTED,
                            }),
                        )
                    }
                } else if line.starts_with("POST /v1/mcp ") {
                    let rpc: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                    (
                        "200 OK",
                        json!({"jsonrpc": "2.0", "id": rpc["id"], "result": {"serverInfo": {"name": "refab"}}}),
                    )
                } else {
                    (
                        "404 Not Found",
                        json!({"error": {"code": "not_found", "message": "not found"}}),
                    )
                };
                let answer = answer.to_string();
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                    answer.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    (addr, rec)
}

fn client_for(addr: SocketAddr) -> TrayClient {
    TrayClient::new(&Ready {
        loopback: addr,
        lan: None,
        cert_fingerprint: "0".repeat(64),
        tray_credential: Secret::new(CREDENTIAL.to_owned()),
        token_keys: TokenKeySet { keys: vec![] },
    })
}

fn info(exe: &str, port: u16) -> InstallInfo {
    InstallInfo {
        exe: exe.into(),
        port,
        data_dir: r"C:\ProgramData\Refab".into(),
        version: "0.1.0".into(),
    }
}

/// Every entry of the zip at `path`, by name.
fn entries(path: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    let mut out = BTreeMap::new();
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).unwrap();
        let mut bytes = Vec::new();
        f.read_to_end(&mut bytes).unwrap();
        out.insert(f.name().unwrap().to_string(), bytes);
    }
    out
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|w| w == needle.as_bytes())
}

/// The keys the MCPB 0.3 schema allows (github.com/anthropics/mcpb,
/// `src/schemas/0.3.ts`; its objects are strict).
const MANIFEST_KEYS: &[&str] = &[
    "$schema",
    "manifest_version",
    "name",
    "display_name",
    "version",
    "description",
    "long_description",
    "author",
    "repository",
    "homepage",
    "documentation",
    "support",
    "icon",
    "icons",
    "screenshots",
    "localization",
    "server",
    "tools",
    "tools_generated",
    "prompts",
    "prompts_generated",
    "keywords",
    "license",
    "privacy_policies",
    "compatibility",
    "user_config",
    "_meta",
];
const OPTION_KEYS: &[&str] = &[
    "type",
    "title",
    "description",
    "required",
    "default",
    "multiple",
    "sensitive",
    "min",
    "max",
];

fn assert_mcpb_shape(m: &Value) {
    for key in m.as_object().unwrap().keys() {
        assert!(MANIFEST_KEYS.contains(&key.as_str()), "manifest key {key}");
    }
    for key in ["manifest_version", "name", "version", "description"] {
        assert!(m[key].is_string(), "{key}");
    }
    assert!(m["author"]["name"].is_string());
    let server = m["server"].as_object().unwrap();
    let mut keys: Vec<_> = server.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["entry_point", "mcp_config", "type"]);
    assert!(["python", "node", "binary"].contains(&m["server"]["type"].as_str().unwrap()));
    let cfg = m["server"]["mcp_config"].as_object().unwrap();
    for key in cfg.keys() {
        assert!(["command", "args", "env", "platform_overrides"].contains(&key.as_str()));
    }
    for (_, v) in m["server"]["mcp_config"]["env"].as_object().unwrap() {
        assert!(v.is_string());
    }
    for (_, option) in m["user_config"].as_object().unwrap() {
        for key in option.as_object().unwrap().keys() {
            assert!(OPTION_KEYS.contains(&key.as_str()), "option key {key}");
        }
        assert!(option["title"].is_string() && option["description"].is_string());
    }
}

/// Claude Desktop's substitution in `mcp_config` (MCPB `getMcpConfigForManifest`):
/// `${__dirname}`, `${/}` and each `${user_config.<key>}` replaced in every
/// string. A required option left empty: no server is started (`None`).
fn substitute(manifest: &Value, dirname: &str, entered: &BTreeMap<&str, &str>) -> Option<Value> {
    for (key, option) in manifest["user_config"].as_object().unwrap() {
        if option["required"] == true && entered.get(key.as_str()).is_none_or(|v| v.is_empty()) {
            return None;
        }
    }
    let mut vars: Vec<(String, String)> = vec![
        ("__dirname".into(), dirname.into()),
        ("/".into(), "\\".into()),
        ("pathSeparator".into(), "\\".into()),
    ];
    for (k, v) in entered {
        vars.push((format!("user_config.{k}"), (*v).into()));
    }
    fn walk(v: &Value, vars: &[(String, String)]) -> Value {
        match v {
            Value::String(s) => {
                let mut s = s.clone();
                for (k, r) in vars {
                    s = s.replace(&format!("${{{k}}}"), r);
                }
                Value::String(s)
            }
            Value::Array(a) => Value::Array(a.iter().map(|x| walk(x, vars)).collect()),
            Value::Object(o) => {
                Value::Object(o.iter().map(|(k, x)| (k.clone(), walk(x, vars))).collect())
            }
            other => other.clone(),
        }
    }
    Some(walk(&manifest["server"]["mcp_config"], &vars))
}

/// The saved file, every entry in it and everything logged hold neither the
/// token the server made nor the tray credential; the token's only trace is
/// Claude Desktop's sensitive, required field.
#[tokio::test(flavor = "current_thread")]
async fn extension_file_holds_no_secret() {
    let captured = Captured::default();
    let writer = captured.clone();
    let _log = tracing::subscriber::set_default(
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish(),
    );

    let (addr, rec) = stand_in(false).await;
    let client = client_for(addr);
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join(FILE_NAME);
    let install = info(r"C:\Program Files\Refab\refab-api.exe", 47100);
    let added = add_to_claude_desktop(
        Some(&client),
        &install,
        &dest,
        "Claude Desktop",
        &["view".into(), "prepare".into()],
        None,
    )
    .await
    .unwrap();
    // The grant was made, as `create_grant` makes it, and its token goes
    // to the window once.
    assert_eq!(added.token, MINTED);
    assert_eq!(added.file, FILE_NAME);
    assert_eq!(added.grant.name, "Claude Desktop");
    let reqs = rec.requests();
    assert_eq!(reqs.len(), 1);
    assert!(reqs[0].0.starts_with("POST /v1/grants "));
    assert_eq!(
        serde_json::from_str::<Value>(&reqs[0].2).unwrap(),
        json!({"name": "Claude Desktop", "scopes": ["view", "prepare"], "printers": null})
    );

    // The file: neither secret, raw or inflated; no other file next to it.
    let raw = std::fs::read(&dest).unwrap();
    for secret in [MINTED, CREDENTIAL, "rfa.", "rft."] {
        assert!(!contains(&raw, secret), "{secret} in the file");
    }
    let files = entries(&dest);
    assert_eq!(
        files.keys().map(String::as_str).collect::<Vec<_>>(),
        ["icon.png", "manifest.json"]
    );
    for (name, bytes) in &files {
        for secret in [MINTED, CREDENTIAL, "rfa.", "rft."] {
            assert!(!contains(bytes, secret), "{secret} in {name}");
        }
    }
    let listed: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(listed, [FILE_NAME]);

    // The manifest is the spec's, a valid MCPB 0.3 manifest, and the token
    // is Claude Desktop's sensitive, required field.
    let manifest: Value = serde_json::from_slice(&files["manifest.json"]).unwrap();
    assert_eq!(manifest, extension::manifest(&install));
    assert_mcpb_shape(&manifest);
    assert_eq!(manifest["manifest_version"], "0.3");
    assert_eq!(
        manifest["server"]["mcp_config"],
        json!({
            "command": install.exe, "args": ["mcp"],
            "env": {"REFAB_AGENT_TOKEN": "${user_config.agent_token}"},
        })
    );
    assert_eq!(
        manifest["server"]["mcp_config"]["env"]["REFAB_AGENT_TOKEN"],
        TOKEN_REFERENCE
    );
    let field = &manifest["user_config"][TOKEN_KEY];
    assert_eq!(field["type"], "string");
    assert_eq!(field["sensitive"], true);
    assert_eq!(field["required"], true);
    assert!(
        field.get("default").is_none(),
        "a default would be stored in the file"
    );
    assert_eq!(manifest["user_config"].as_object().unwrap().len(), 1);

    // Nothing logged holds either secret, and the capture works.
    let log = String::from_utf8_lossy(&captured.0.lock().unwrap()).into_owned();
    assert!(log.contains("extension saved"), "the capture works: {log}");
    assert!(!log.contains(MINTED), "the token was logged");
    assert!(!log.contains(CREDENTIAL), "the credential was logged");
}

/// Claude Desktop starts what the manifest says, with the token the person
/// entered in its own field: the stdio launcher (here its test stand-in,
/// which follows `mcp-tools.md`'s launcher) reaches the server's `/v1/mcp`
/// on 127.0.0.1 with that token as the bearer. Without a token, nothing
/// starts.
#[tokio::test(flavor = "multi_thread")]
async fn extension_starts_stdio_server_with_entered_token() {
    let (addr, rec) = stand_in(false).await;
    let exe = fake_server();
    let install = info(exe.to_str().unwrap(), addr.port());
    assert_ne!(addr.port(), extension::DEFAULT_PORT);
    let manifest = extension::manifest(&install);
    // The server is the installed program itself, not a file in the
    // extension: no `${__dirname}`.
    assert_eq!(manifest["server"]["entry_point"], install.exe);
    assert!(!manifest.to_string().contains("__dirname"));

    // A required token left empty: Claude Desktop starts nothing.
    assert!(substitute(&manifest, r"C:\ext\refab", &BTreeMap::new()).is_none());
    assert!(
        substitute(
            &manifest,
            r"C:\ext\refab",
            &BTreeMap::from([(TOKEN_KEY, "")])
        )
        .is_none()
    );

    let entered = "rfa.ENTEREDinCLAUDEdesktop0123456789abcdefghijklmnop";
    let config = substitute(
        &manifest,
        r"C:\ext\refab",
        &BTreeMap::from([(TOKEN_KEY, entered)]),
    )
    .unwrap();
    assert_eq!(config["env"]["REFAB_AGENT_TOKEN"], entered);
    assert_eq!(
        config["env"]["REFAB_LISTEN_ADDR"],
        format!("127.0.0.1:{}", addr.port())
    );

    let mut command = tokio::process::Command::new(config["command"].as_str().unwrap());
    for a in config["args"].as_array().unwrap() {
        command.arg(a.as_str().unwrap());
    }
    // Claude Desktop's own environment, without anything of Refab's.
    command.env_remove("REFAB_AGENT_TOKEN");
    command.env_remove("REFAB_LISTEN_ADDR");
    for (k, v) in config["env"].as_object().unwrap() {
        command.env(k, v.as_str().unwrap());
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap()).lines();
    stdin
        .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n")
        .await
        .unwrap();
    let line = tokio::time::timeout(support::WAIT, stdout.next_line())
        .await
        .expect("the launcher answered")
        .unwrap()
        .unwrap();
    let answer: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(answer["id"], 1);
    assert_eq!(answer["result"]["serverInfo"]["name"], "refab");
    let reqs = rec.requests();
    assert_eq!(reqs.len(), 1);
    assert!(reqs[0].0.starts_with("POST /v1/mcp "));
    assert_eq!(
        reqs[0].1.as_deref(),
        Some(format!("Bearer {entered}").as_str())
    );
    drop(stdin);
    let _ = child.kill().await;
}

/// The command is the tray's own: in the window's list, behind its own
/// press, never a route of `api`; and it leaves nothing behind when it
/// cannot finish (no server, a refused grant).
#[tokio::test(flavor = "current_thread")]
async fn add_to_claude_desktop_is_tray_only() {
    assert!(COMMANDS.contains(&"add_to_claude_desktop"));
    assert!(PRESS_COMMANDS.contains(&"add_to_claude_desktop"));
    // The shell checks the press before the dialog or anything else.
    let shell =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/shell/mod.rs"))
            .unwrap();
    let start = shell.find("async fn add_to_claude_desktop(").unwrap();
    let body = &shell[start..];
    let check = body
        .find("pressed(&guard, \"add_to_claude_desktop\", activation.as_ref())?")
        .unwrap();
    for act in [
        "choose_file(",
        "extension::add_to_claude_desktop(",
        "install_info(",
    ] {
        assert!(check < body.find(act).unwrap(), "{act} before the press");
    }
    // It takes no token from the window.
    let args = &body[..body.find(") -> UiResult").unwrap()];
    assert!(!args.contains("token"), "{args}");
    // No route of `api` reaches grants.
    assert!(ROUTES.iter().all(|r| !r.pattern.starts_with("/v1/grants")));

    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join(FILE_NAME);
    let install = info(r"C:\Program Files\Refab\refab-api.exe", 47100);
    // The server is not running: nothing written.
    let e = add_to_claude_desktop(
        None,
        &install,
        &dest,
        "Claude Desktop",
        &["view".into()],
        None,
    )
    .await
    .unwrap_err();
    assert_eq!(e.code, "server_down");
    // The server refuses the grant: the file is gone again, its words shown.
    let (addr, rec) = stand_in(true).await;
    let client = client_for(addr);
    let e = add_to_claude_desktop(Some(&client), &install, &dest, "Claude Desktop", &[], None)
        .await
        .unwrap_err();
    assert_eq!(e.code, "bad_scopes");
    assert_eq!(e.message, "Choose at least one scope.");
    assert_eq!(rec.requests().len(), 1);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}
