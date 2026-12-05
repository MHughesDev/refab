//! Refab's own `refab` entry in Claude Code's and Claude Desktop's MCP
//! settings files (ADR-0057, W-08; `desktop-app.md`, "Claude on this PC").
//!
//! Refab edits two files it does not own, so every change here is a careful
//! merge:
//! - the file is parsed; anything that is not a JSON object, or whose
//!   `mcpServers` is not an object, is left untouched and reported;
//! - only `mcpServers.refab` changes. Every other key, at every depth, keeps
//!   its value and its order ([`Json`] is an order-preserving JSON value of
//!   our own, so the workspace's `serde_json` keeps its default features);
//! - a `refab` entry that is not Refab's own is never overwritten or
//!   removed, only reported ([`is_refabs`]);
//! - before the first change, the file's bytes are copied once to
//!   `<file>.refab-backup`, never overwritten later;
//! - the new text is written to `<file>.refab-tmp` and renamed over the
//!   file, so a reader sees the old file or the new one, never half.
//!
//! The entry holds the command and its arguments only, never a token or any
//! secret: `refab-api mcp --local-grant` reads the token itself.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::ser::{Serialize, SerializeMap, SerializeSeq, Serializer};
use serde_json::Number;

/// The key of Refab's entry under `mcpServers`.
pub const SERVER_NAME: &str = "refab";
/// The arguments of Refab's entry, exactly.
pub const ARGS: [&str; 2] = ["mcp", "--local-grant"];
/// The suffix of the one-time backup.
pub const BACKUP_SUFFIX: &str = ".refab-backup";
/// The suffix of the file written before the rename.
pub const TMP_SUFFIX: &str = ".refab-tmp";

/// A JSON value that keeps the order of every object's keys.
#[derive(Clone, Debug, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Number(Number),
    String(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    /// The member `key` of an object.
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Object(members) => members.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Json::String(s) => Some(s),
            _ => None,
        }
    }

    /// Parse JSON text, keeping key order.
    pub fn parse(text: &str) -> Result<Json, serde_json::Error> {
        serde_json::from_str(text)
    }

    /// Two-space indented JSON text.
    pub fn to_pretty(&self) -> String {
        serde_json::to_string_pretty(self).expect("a JSON value always serializes")
    }
}

impl Serialize for Json {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Json::Null => s.serialize_unit(),
            Json::Bool(b) => s.serialize_bool(*b),
            Json::Number(n) => n.serialize(s),
            Json::String(v) => s.serialize_str(v),
            Json::Array(items) => {
                let mut seq = s.serialize_seq(Some(items.len()))?;
                for item in items {
                    seq.serialize_element(item)?;
                }
                seq.end()
            }
            Json::Object(members) => {
                let mut map = s.serialize_map(Some(members.len()))?;
                for (k, v) in members {
                    map.serialize_entry(k, v)?;
                }
                map.end()
            }
        }
    }
}

struct JsonVisitor;

impl<'de> Visitor<'de> for JsonVisitor {
    type Value = Json;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("any JSON value")
    }

    fn visit_unit<E>(self) -> Result<Json, E> {
        Ok(Json::Null)
    }

    fn visit_none<E>(self) -> Result<Json, E> {
        Ok(Json::Null)
    }

    fn visit_bool<E>(self, v: bool) -> Result<Json, E> {
        Ok(Json::Bool(v))
    }

    fn visit_i64<E>(self, v: i64) -> Result<Json, E> {
        Ok(Json::Number(v.into()))
    }

    fn visit_u64<E>(self, v: u64) -> Result<Json, E> {
        Ok(Json::Number(v.into()))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Json, E> {
        Number::from_f64(v)
            .map(Json::Number)
            .ok_or_else(|| E::custom("not a finite number"))
    }

    fn visit_str<E>(self, v: &str) -> Result<Json, E> {
        Ok(Json::String(v.to_owned()))
    }

    fn visit_string<E>(self, v: String) -> Result<Json, E> {
        Ok(Json::String(v))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Json, A::Error> {
        let mut items = Vec::new();
        while let Some(item) = seq.next_element()? {
            items.push(item);
        }
        Ok(Json::Array(items))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Json, A::Error> {
        let mut members = Vec::new();
        while let Some((k, v)) = map.next_entry::<String, Json>()? {
            members.push((k, v));
        }
        Ok(Json::Object(members))
    }
}

impl<'de> Deserialize<'de> for Json {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Json, D::Error> {
        d.deserialize_any(JsonVisitor)
    }
}

/// Which Claude app a file belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum App {
    /// Claude Code: user-scope servers in `%USERPROFILE%\.claude.json`.
    ClaudeCode,
    /// Claude Desktop: `claude_desktop_config.json`.
    ClaudeDesktop,
}

/// What Refab registers: the server program and the environment the
/// launcher needs (`REFAB_LISTEN_ADDR` off port 47100, `REFAB_DATA_DIR` off
/// the default data folder). Never a token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The full path of `refab-api.exe`.
    pub exe: String,
    /// Environment variables, in order.
    pub env: Vec<(String, String)>,
}

impl Entry {
    /// The entry as `app` reads it: Claude Code's has `"type": "stdio"`.
    pub fn json(&self, app: App) -> Json {
        let mut members = Vec::new();
        if app == App::ClaudeCode {
            members.push(("type".into(), Json::String("stdio".into())));
        }
        members.push(("command".into(), Json::String(self.exe.clone())));
        members.push((
            "args".into(),
            Json::Array(ARGS.iter().map(|a| Json::String((*a).into())).collect()),
        ));
        if !self.env.is_empty() {
            members.push((
                "env".into(),
                Json::Object(
                    self.env
                        .iter()
                        .map(|(k, v)| (k.clone(), Json::String(v.clone())))
                        .collect(),
                ),
            ));
        }
        Json::Object(members)
    }
}

/// Is this `refab` entry Refab's own: arguments exactly
/// `["mcp", "--local-grant"]`, and a command that is this install's server
/// program `exe` or names a program called `refab-api.exe` (or
/// `refab-api`), wherever it is installed?
pub fn is_refabs(entry: &Json, exe: Option<&str>) -> bool {
    let args_ok = match entry.get("args") {
        Some(Json::Array(items)) => {
            items.len() == ARGS.len()
                && items
                    .iter()
                    .zip(ARGS)
                    .all(|(item, want)| item.as_str() == Some(want))
        }
        _ => false,
    };
    let command = entry.get("command").and_then(Json::as_str);
    let named = command
        .and_then(|c| c.rsplit(['\\', '/']).next())
        .map(|name| name.trim_matches('"').to_ascii_lowercase())
        .is_some_and(|name| name == "refab-api.exe" || name == "refab-api");
    let command_ok = named || (command.is_some() && command == exe);
    args_ok && command_ok
}

/// What happened to one file.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "outcome", content = "reason", rename_all = "snake_case")]
pub enum Change {
    /// Refab's entry was written (added or updated).
    Connected,
    /// Refab's entry was already exactly this; nothing was written.
    AlreadyConnected,
    /// Refab's entry was removed.
    Removed,
    /// There was no Refab entry (or no file) to remove.
    NotThere,
    /// The file is not JSON Refab can merge into; it was left untouched.
    Unparsable,
    /// `mcpServers.refab` is someone else's; it was left untouched.
    Taken,
    /// Reading or writing failed (no secret in the reason).
    Failed(String),
}

impl Change {
    /// Refab's entry is in the file now.
    pub fn connected(&self) -> bool {
        matches!(self, Change::Connected | Change::AlreadyConnected)
    }
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// The file's text, or `None` if there is no file.
fn read(path: &Path) -> Result<Option<String>, Change> {
    match fs::read(path) {
        Ok(bytes) => String::from_utf8(bytes)
            .map(Some)
            .map_err(|_| Change::Unparsable),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Change::Failed(format!(
            "cannot read the file: {}",
            e.kind()
        ))),
    }
}

/// Copy the original once to `<file>.refab-backup`, then write `text`
/// through `<file>.refab-tmp` and rename it over the file.
fn write(path: &Path, original: Option<&str>, text: &str) -> Result<(), Change> {
    let failed = |what: &str, e: io::Error| Change::Failed(format!("{what}: {}", e.kind()));
    if let Some(original) = original {
        let backup = with_suffix(path, BACKUP_SUFFIX);
        if !backup.exists() {
            fs::write(&backup, original).map_err(|e| failed("cannot write the backup", e))?;
        }
    }
    let tmp = with_suffix(path, TMP_SUFFIX);
    if let Err(e) = fs::write(&tmp, text) {
        let _ = fs::remove_file(&tmp);
        return Err(failed("cannot write the file", e));
    }
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        failed("cannot replace the file", e)
    })
}

/// A byte-order mark some Windows editors write; kept as it was.
const BOM: char = '\u{feff}';

fn render(root: &Json, original: Option<&str>) -> String {
    let mut text = String::new();
    if original.is_some_and(|o| o.starts_with(BOM)) {
        text.push(BOM);
    }
    text.push_str(&root.to_pretty());
    if original.is_none_or(|o| o.ends_with('\n')) {
        text.push('\n');
    }
    text
}

/// The members of the top-level object, or `Unparsable`.
fn parse_root(text: Option<&str>) -> Result<Vec<(String, Json)>, Change> {
    match text.map(|t| t.strip_prefix(BOM).unwrap_or(t)) {
        None => Ok(Vec::new()),
        Some(t) if t.trim().is_empty() => Ok(Vec::new()),
        Some(t) => match Json::parse(t) {
            Ok(Json::Object(members)) => Ok(members),
            _ => Err(Change::Unparsable),
        },
    }
}

/// Put Refab's entry for `app` into `path` (created if missing: the caller
/// only asks when the app is installed).
pub fn register(path: &Path, app: App, entry: &Entry) -> Change {
    let original = match read(path) {
        Ok(t) => t,
        Err(change) => return change,
    };
    let mut root = match parse_root(original.as_deref()) {
        Ok(r) => r,
        Err(change) => return change,
    };
    let want = entry.json(app);
    let servers_at = match root.iter().position(|(k, _)| k == "mcpServers") {
        Some(i) => i,
        None => {
            root.push(("mcpServers".into(), Json::Object(Vec::new())));
            root.len() - 1
        }
    };
    let Json::Object(servers) = &mut root[servers_at].1 else {
        return Change::Unparsable;
    };
    match servers.iter_mut().find(|(k, _)| k == SERVER_NAME) {
        Some((_, existing)) if !is_refabs(existing, Some(&entry.exe)) => return Change::Taken,
        Some((_, existing)) if *existing == want => return Change::AlreadyConnected,
        Some((_, existing)) => *existing = want,
        None => servers.push((SERVER_NAME.into(), want)),
    }
    let text = render(&Json::Object(root), original.as_deref());
    match write(path, original.as_deref(), &text) {
        Ok(()) => Change::Connected,
        Err(change) => change,
    }
}

/// Remove Refab's own entry from `path` (`exe`: this install's server
/// program, see [`is_refabs`]); anything else is left.
pub fn unregister(path: &Path, exe: Option<&str>) -> Change {
    let original = match read(path) {
        Ok(Some(t)) => t,
        Ok(None) => return Change::NotThere,
        Err(change) => return change,
    };
    let mut root = match parse_root(Some(&original)) {
        Ok(r) => r,
        Err(change) => return change,
    };
    let Some((_, servers)) = root.iter_mut().find(|(k, _)| k == "mcpServers") else {
        return Change::NotThere;
    };
    let Json::Object(servers) = servers else {
        return Change::Unparsable;
    };
    let Some(at) = servers.iter().position(|(k, _)| k == SERVER_NAME) else {
        return Change::NotThere;
    };
    if !is_refabs(&servers[at].1, exe) {
        return Change::Taken;
    }
    servers.remove(at);
    let text = render(&Json::Object(root), Some(&original));
    match write(path, Some(&original), &text) {
        Ok(()) => Change::Removed,
        Err(change) => change,
    }
}

#[cfg(test)]
mod tests;
