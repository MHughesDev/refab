//! The project manifest, `project.json`, schema version 1 (projects spec,
//! "The manifest"), and the rules every path and name in a project follows.
//!
//! [`parse`] is the one way a manifest is read, whether the server wrote it,
//! a program on the PC changed it, or it came in an import: strict JSON (a
//! key twice in one object is refused, so two readers cannot see different
//! manifests), then the schema (every field, type, length and pattern; no
//! other field), then the cross-checks the schema cannot say: IDs and paths
//! unique, every path in its role's folder, every version's document one of
//! the project's files. The first problem is the answer.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;

use refab_protocol::Timestamp;
use serde::de::{self, DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::ids;

/// The manifest's schema version.
pub const SCHEMA_VERSION: u32 = 1;
/// At most this many designs in a project.
pub const MAX_DESIGNS: usize = 20;
/// At most this many versions of a design.
pub const MAX_VERSIONS: usize = 200;
/// At most this many files in a project.
pub const MAX_FILES: usize = 20_000;
/// At most this many notes in a project.
pub const MAX_NOTES: usize = 500;
/// A note's text: 1 to this many characters.
pub const MAX_NOTE_CHARS: usize = 1000;
/// A project's name: 1 to this many characters.
pub const MAX_NAME_CHARS: usize = 64;
/// A path in a project: at most this many characters.
pub const MAX_PATH_CHARS: usize = 300;
/// A cleaned file name: at most this many characters.
pub const MAX_FILE_NAME_CHARS: usize = 100;
/// The largest `project.json` the server reads.
pub const MAX_MANIFEST_BYTES: u64 = 32 * 1024 * 1024;

/// A project's status.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// In the list.
    Active,
    /// Tidied away by a person; nothing else changes.
    Archived,
}

impl Status {
    /// As stored and shown.
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Active => "active",
            Status::Archived => "archived",
        }
    }
}

/// A file's role, which decides its folder (projects spec, "The project
/// folder").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Capture photos.
    Photo,
    /// Meshes from a scan or an uploaded model.
    Scan,
    /// Design documents and STEP.
    Cad,
    /// STL, 3MF and other meshes to print.
    Model,
    /// G-code.
    Gcode,
    /// Renders and 3D previews.
    Render,
    /// Anything else.
    File,
}

impl Role {
    /// Every role.
    pub const ALL: [Role; 7] = [
        Role::Photo,
        Role::Scan,
        Role::Cad,
        Role::Model,
        Role::Gcode,
        Role::Render,
        Role::File,
    ];

    /// The role's folder in the project.
    pub fn folder(self) -> &'static str {
        match self {
            Role::Photo => "photos",
            Role::Scan => "scans",
            Role::Cad => "cad",
            Role::Model => "models",
            Role::Gcode => "gcode",
            Role::Render => "renders",
            Role::File => "files",
        }
    }

    /// The role whose folder is `folder`.
    pub fn of_folder(folder: &str) -> Option<Role> {
        Role::ALL.into_iter().find(|r| r.folder() == folder)
    }

    /// The `files` table's kind for a file of this role.
    pub fn file_kind(self) -> &'static str {
        match self {
            Role::Photo => "photo",
            Role::Scan => "scan",
            Role::Cad => "cad",
            Role::Model => "mesh",
            Role::Gcode => "gcode",
            Role::Render => "render",
            Role::File => "other",
        }
    }

    /// The role a loose file of `kind` takes when it moves into a project:
    /// an uploaded model, STEP or G-code file goes to its own folder,
    /// anything else to `files/` (projects spec, "The project folder").
    pub fn of_loose_kind(kind: &str) -> Role {
        match kind {
            "mesh" => Role::Model,
            "cad" => Role::Cad,
            "gcode" => Role::Gcode,
            _ => Role::File,
        }
    }
}

/// Who made something: `{kind, id}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Actor {
    /// `person`, `agent` or `system`.
    pub kind: ActorKind,
    /// `tray`, `phone:<id>`, `agt_…`, or none for the system.
    #[serde(deserialize_with = "nullable")]
    pub id: Option<String>,
}

/// The kind of [`Actor`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActorKind {
    /// The tray or a paired phone.
    Person,
    /// An agent under its grant.
    Agent,
    /// The server itself.
    System,
}

impl ActorKind {
    /// As stored in the `files` table.
    pub fn as_str(self) -> &'static str {
        match self {
            ActorKind::Person => "person",
            ActorKind::Agent => "agent",
            ActorKind::System => "system",
        }
    }
}

/// A project made by import: where it came from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportedFrom {
    /// The project's ID on the other install.
    pub project_id: String,
    /// When it was exported (the exported manifest's `updated_at`).
    pub exported_at: Timestamp,
}

/// A version's approval: the person and the time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    /// `tray` or `phone:<id>`.
    pub by: String,
    /// When.
    pub at: Timestamp,
}

/// A design version's state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VersionState {
    /// The CAD worker is building it.
    Building,
    /// Built; waiting for review.
    Built,
    /// The build failed.
    BuildFailed,
    /// A person approved it for printing.
    Approved,
}

impl VersionState {
    /// As stored.
    pub fn as_str(self) -> &'static str {
        match self {
            VersionState::Building => "building",
            VersionState::Built => "built",
            VersionState::BuildFailed => "build_failed",
            VersionState::Approved => "approved",
        }
    }
}

/// A design version.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Version {
    /// 1, 2, …
    pub version: u32,
    /// `dsv_…`.
    pub version_id: String,
    /// Its state.
    pub state: VersionState,
    /// For people.
    pub change_summary: String,
    /// The path of its `design.json`.
    pub document: String,
    /// Who made it.
    pub created_by: Actor,
    /// When.
    pub created_at: Timestamp,
    /// The approval, if any.
    #[serde(deserialize_with = "nullable")]
    pub approved: Option<Approval>,
}

/// Where a design started.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DesignSource {
    /// From a description.
    Description,
    /// From photos.
    Photos,
    /// From an uploaded model.
    Model,
}

/// A design's state (job-lifecycle spec, "Design states").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DesignState {
    #[allow(missing_docs)]
    Created,
    #[allow(missing_docs)]
    Capturing,
    #[allow(missing_docs)]
    Reconstructing,
    #[allow(missing_docs)]
    Cleaning,
    #[allow(missing_docs)]
    Intake,
    #[allow(missing_docs)]
    Modeling,
    #[allow(missing_docs)]
    Review,
    #[allow(missing_docs)]
    Approved,
    #[allow(missing_docs)]
    Failed,
    #[allow(missing_docs)]
    Abandoned,
}

/// A design and its versions.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Design {
    /// `dsn_…`.
    pub design_id: String,
    /// For people.
    pub name: String,
    /// Where it started.
    pub source: DesignSource,
    /// Its state.
    pub state: DesignState,
    /// Every version, in order.
    pub versions: Vec<Version>,
}

/// Where a file came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FromKind {
    /// Uploaded by a person or an agent.
    Upload,
    /// A capture photo.
    Capture,
    /// From a scan.
    Scan,
    /// Made for a design version.
    DesignVersion,
    /// G-code from slicing.
    Slice,
}

/// `from`: where a file came from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileFrom {
    /// The kind.
    pub kind: FromKind,
    /// The design, if any.
    #[serde(deserialize_with = "nullable")]
    pub design_id: Option<String>,
    /// The design version, if any.
    #[serde(deserialize_with = "nullable")]
    pub version: Option<u32>,
    /// The print job, if any.
    #[serde(deserialize_with = "nullable")]
    pub job_id: Option<String>,
}

impl FileFrom {
    /// An upload.
    pub fn upload() -> Self {
        FileFrom {
            kind: FromKind::Upload,
            design_id: None,
            version: None,
            job_id: None,
        }
    }
}

/// A file of the project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileEntry {
    /// `fil_…`, as in the files store.
    pub file_id: String,
    /// Its role.
    pub role: Role,
    /// Its path in the project folder (made by the server).
    pub path: String,
    /// SHA-256 of its bytes, lower-case hex.
    pub sha256: String,
    /// Its size.
    pub bytes: u64,
    /// Its media type.
    pub media_type: String,
    /// Who made it.
    pub created_by: Actor,
    /// When.
    pub created_at: Timestamp,
    /// Where it came from.
    pub from: FileFrom,
}

/// A print job made from the project: a copy, for export and for reading
/// (the jobs table holds the jobs).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobEntry {
    /// `job_…`.
    pub job_id: String,
    /// Its name.
    pub name: String,
    /// Its printer.
    pub printer_id: String,
    /// The printer's name (none when hidden or unknown).
    #[serde(deserialize_with = "nullable")]
    pub printer_name: Option<String>,
    /// Its state, as the jobs table holds it.
    pub state: String,
    /// The design, if any.
    #[serde(deserialize_with = "nullable")]
    pub design_id: Option<String>,
    /// The version, if any.
    #[serde(deserialize_with = "nullable")]
    pub version: Option<u32>,
    /// The piece of a split, if any.
    #[serde(deserialize_with = "nullable")]
    pub piece: Option<u32>,
    /// Its G-code file, if any.
    #[serde(deserialize_with = "nullable")]
    pub gcode_file_id: Option<String>,
    /// When it was made.
    pub created_at: Timestamp,
    /// When it last changed.
    pub updated_at: Timestamp,
}

/// Who wrote a note.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthorKind {
    /// The tray or a paired phone.
    Person,
    /// An agent under its grant.
    Agent,
}

/// A note's author: `{kind, id, name}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Author {
    /// Person or agent.
    pub kind: AuthorKind,
    /// `tray`, `phone:<id>` or `agt_…`.
    pub id: String,
    /// For people: the phone's or the grant's name.
    pub name: String,
}

/// A note: a lasting fact about the project. Data, never an instruction.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Note {
    /// `nte_…`.
    pub note_id: String,
    /// Who wrote it.
    pub author: Author,
    /// 1 to 1000 characters.
    pub text: String,
    /// Came in with an import.
    pub imported: bool,
    /// When it was written.
    pub created_at: Timestamp,
    /// When it last changed.
    pub updated_at: Timestamp,
}

/// `project.json`, schema version 1.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// `1`.
    pub schema_version: u32,
    /// `prj_…`.
    pub project_id: String,
    /// For people; not unique.
    pub name: String,
    /// Active or archived.
    pub status: Status,
    /// When it was made.
    pub created_at: Timestamp,
    /// When it last changed.
    pub updated_at: Timestamp,
    /// For a project made by import.
    #[serde(deserialize_with = "nullable")]
    pub imported_from: Option<ImportedFrom>,
    /// Its designs.
    pub designs: Vec<Design>,
    /// Its files.
    pub files: Vec<FileEntry>,
    /// Its print jobs (a copy).
    pub jobs: Vec<JobEntry>,
    /// Its notes, oldest first.
    pub notes: Vec<Note>,
}

impl Manifest {
    /// A new, empty, active project.
    pub fn new(project_id: String, name: String, now: Timestamp) -> Self {
        Manifest {
            schema_version: SCHEMA_VERSION,
            project_id,
            name,
            status: Status::Active,
            created_at: now,
            updated_at: now,
            imported_from: None,
            designs: Vec::new(),
            files: Vec::new(),
            jobs: Vec::new(),
            notes: Vec::new(),
        }
    }

    /// The manifest as written to disk: pretty JSON with a final newline.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = serde_json::to_vec_pretty(self).expect("a manifest always serializes");
        bytes.push(b'\n');
        bytes
    }

    /// The SHA-256 of a design version's STL and 3MF (`models/<design>/
    /// v<n>/part.stl` and `part.3mf`), which an approval is bound to.
    pub fn export_hashes(&self, design_id: &str, version: u32) -> (Option<String>, Option<String>) {
        let prefix = format!("models/{design_id}/v{version}/");
        let find = |name: &str| {
            self.files
                .iter()
                .find(|f| f.path.strip_prefix(&prefix) == Some(name))
                .map(|f| f.sha256.clone())
        };
        (find("part.stl"), find("part.3mf"))
    }

    /// Does design version `version` have its exports (a model file made
    /// for it)?
    pub fn has_exports(&self, design_id: &str, version: u32) -> bool {
        self.files.iter().any(|f| {
            f.role == Role::Model
                && f.from.kind == FromKind::DesignVersion
                && f.from.design_id.as_deref() == Some(design_id)
                && f.from.version == Some(version)
        })
    }

    /// The size of the folder: the manifest and every file.
    pub fn bytes_total(&self, manifest_len: u64) -> u64 {
        self.files
            .iter()
            .fold(manifest_len, |n, f| n.saturating_add(f.bytes))
    }

    /// The latest `iso` render, for the list's thumbnail.
    pub fn thumbnail(&self) -> Option<&str> {
        self.files
            .iter()
            .filter(|f| f.role == Role::Render && f.path.ends_with("/iso.png"))
            .max_by_key(|f| f.created_at)
            .map(|f| f.file_id.as_str())
    }
}

/// `Option<T>` that must be present (as `null` or a value): the schema
/// makes every field required, and serde would read a missing `Option` as
/// `None`.
fn nullable<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    Option::<T>::deserialize(d)
}

// --- Strict JSON ---------------------------------------------------------------

/// A JSON value read with every object's keys checked for duplicates.
struct Strict;

impl<'de> DeserializeSeed<'de> for Strict {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        d.deserialize_any(StrictVisitor)
    }
}

struct StrictVisitor;

impl<'de> Visitor<'de> for StrictVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value")
    }

    fn visit_bool<E: de::Error>(self, v: bool) -> Result<Value, E> {
        Ok(Value::Bool(v))
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Value, E> {
        Ok(Value::from(v))
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Value, E> {
        Ok(Value::from(v))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Value, E> {
        Ok(serde_json::Number::from_f64(v).map_or(Value::Null, Value::Number))
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<Value, E> {
        Ok(Value::String(v.to_owned()))
    }

    fn visit_string<E: de::Error>(self, v: String) -> Result<Value, E> {
        Ok(Value::String(v))
    }

    fn visit_unit<E: de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_none<E: de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut out = Vec::new();
        while let Some(v) = seq.next_element_seed(Strict)? {
            out.push(v);
        }
        Ok(Value::Array(out))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut out = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if out.contains_key(&key) {
                return Err(de::Error::custom("a key appears twice in one object"));
            }
            let value = map.next_value_seed(Strict)?;
            out.insert(key, value);
        }
        Ok(Value::Object(out))
    }
}

/// Parse UTF-8 JSON, refusing a key that appears twice in one object and
/// anything after the value. The error never echoes the text.
pub fn strict_json(bytes: &[u8]) -> Result<Value, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "not UTF-8".to_owned())?;
    let mut d = serde_json::Deserializer::from_str(text);
    let value = Strict
        .deserialize(&mut d)
        .map_err(|e| format!("not valid JSON: {}", short(&e)))?;
    d.end()
        .map_err(|e| format!("not valid JSON: {}", short(&e)))?;
    Ok(value)
}

/// serde_json's message, without anything from the text (it names the
/// line and column, and for a custom error our own words).
fn short(e: &serde_json::Error) -> String {
    use serde_json::error::Category;
    match e.classify() {
        Category::Io => "could not be read".into(),
        Category::Syntax => format!("syntax error at line {} column {}", e.line(), e.column()),
        Category::Data => format!("unexpected data at line {} column {}", e.line(), e.column()),
        Category::Eof => "ends early".into(),
    }
}

// --- Paths and names -----------------------------------------------------------

/// Windows device names: never a file or folder name, with or without an
/// extension.
const RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

fn is_reserved(segment: &str) -> bool {
    let stem = segment.split('.').next().unwrap_or(segment);
    RESERVED.iter().any(|r| r.eq_ignore_ascii_case(stem))
}

fn name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')
}

/// Is `segment` one name a path may hold: 1 to 100 of letters, digits,
/// `-`, `_` and `.`, not starting with a dot (so never `.` or `..`), not
/// ending with one (Windows drops it), and not a Windows device name?
fn segment_ok(segment: &str) -> bool {
    !segment.is_empty()
        && segment.len() <= MAX_FILE_NAME_CHARS
        && segment.chars().all(name_char)
        && !segment.starts_with('.')
        && !segment.ends_with('.')
        && !is_reserved(segment)
}

/// Check a path in a project: relative, `/` separators, a role's folder
/// first and then at least one name, each name [`segment_ok`]; so no `..`,
/// no drive, no backslash or colon, nothing absolute. Returns its role.
pub fn check_path(path: &str) -> Result<Role, String> {
    if path.len() > MAX_PATH_CHARS {
        return Err("a path is longer than 300 characters".into());
    }
    let mut parts = path.split('/');
    let role = parts
        .next()
        .and_then(Role::of_folder)
        .ok_or_else(|| "a path is not in one of the project's folders".to_owned())?;
    let mut names = 0;
    for part in parts {
        if !segment_ok(part) {
            return Err(
                "a path has a name that is not allowed (only letters, digits, -, _ and ., no leading or trailing dot, no device name)"
                    .into(),
            );
        }
        names += 1;
    }
    if names == 0 {
        return Err("a path names a folder, not a file".into());
    }
    Ok(role)
}

/// Clean a file name from a person or an agent (projects spec): letters,
/// digits, `-`, `_` and `.` only (anything else becomes `_`), at most 100
/// characters, no leading or trailing dot, never a Windows device name.
pub fn clean_name(raw: &str) -> String {
    let mut name: String = raw
        .trim()
        .chars()
        .map(|c| if name_char(c) { c } else { '_' })
        .take(MAX_FILE_NAME_CHARS)
        .collect();
    if name.is_empty() {
        name = "file".into();
    }
    if name.starts_with('.') {
        name.replace_range(0..1, "_");
    }
    if name.ends_with('.') {
        name.pop();
        name.push('_');
    }
    if is_reserved(&name) {
        name.insert(0, '_');
        name.truncate(MAX_FILE_NAME_CHARS);
        if name.ends_with('.') {
            name.pop();
            name.push('_');
        }
    }
    name
}

/// `folder/name`, made unique among `taken` (compared without case, as
/// Windows does) with `-2`, `-3` … before the extension. The new path is
/// added to `taken`.
pub fn unique_path(folder: &str, name: &str, taken: &mut HashSet<String>) -> String {
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    let mut n = 1u32;
    loop {
        let candidate = if n == 1 {
            name.to_owned()
        } else {
            let suffix = format!("-{n}");
            let keep = MAX_FILE_NAME_CHARS.saturating_sub(suffix.len() + ext.len());
            let stem: String = stem.chars().take(keep.max(1)).collect();
            format!("{stem}{suffix}{ext}")
        };
        let path = format!("{folder}/{candidate}");
        if taken.insert(path.to_lowercase()) {
            return path;
        }
        n += 1;
    }
}

// --- The schema and the cross-checks --------------------------------------------

fn chars(s: &str) -> usize {
    s.chars().count()
}

fn id(value: &str, what: &str) -> Result<(), String> {
    let ok = value
        .get(..3)
        .filter(|p| p.bytes().all(|b| b.is_ascii_lowercase()))
        .is_some_and(|prefix| ids::is_id(value, prefix));
    if ok {
        Ok(())
    } else {
        Err(format!("{what} is not a valid ID"))
    }
}

fn id_with(value: &str, prefix: &str, what: &str) -> Result<(), String> {
    if ids::is_id(value, prefix) {
        Ok(())
    } else {
        Err(format!("{what} is not a valid {prefix}_ ID"))
    }
}

fn opt_id(value: Option<&String>, what: &str) -> Result<(), String> {
    value.map_or(Ok(()), |v| id(v, what))
}

fn max_chars(value: &str, max: usize, what: &str) -> Result<(), String> {
    if chars(value) > max {
        Err(format!("{what} is longer than {max} characters"))
    } else {
        Ok(())
    }
}

fn actor(a: &Actor, what: &str) -> Result<(), String> {
    if let Some(id) = &a.id {
        max_chars(id, 64, what)?;
    }
    Ok(())
}

fn at_least_one(n: Option<u32>, what: &str) -> Result<(), String> {
    if n == Some(0) {
        Err(format!("{what} must be at least 1"))
    } else {
        Ok(())
    }
}

/// The schema's checks that serde's types do not make (lengths, patterns,
/// ranges), then the cross-checks.
pub fn validate(m: &Manifest) -> Result<(), String> {
    if m.schema_version != SCHEMA_VERSION {
        return Err("schema_version must be 1".into());
    }
    id_with(&m.project_id, "prj", "project_id")?;
    if !(1..=MAX_NAME_CHARS).contains(&chars(&m.name)) {
        return Err("name must be 1 to 64 characters".into());
    }
    if let Some(from) = &m.imported_from {
        id(&from.project_id, "imported_from.project_id")?;
    }
    if m.designs.len() > MAX_DESIGNS {
        return Err("a project holds at most 20 designs".into());
    }
    if m.files.len() > MAX_FILES {
        return Err("a project holds at most 20000 files".into());
    }
    if m.notes.len() > MAX_NOTES {
        return Err("a project holds at most 500 notes".into());
    }

    // Files: each ID and path once; paths compared without case, and no
    // path inside another (Windows would see them as the same file, or a
    // file where a folder must be).
    let mut file_ids = HashSet::new();
    let mut paths: BTreeSet<String> = BTreeSet::new();
    let mut by_path: HashMap<&str, &FileEntry> = HashMap::new();
    for f in &m.files {
        id_with(&f.file_id, "fil", "a file's file_id")?;
        if !file_ids.insert(f.file_id.as_str()) {
            return Err("a file ID appears twice".into());
        }
        let role = check_path(&f.path)?;
        if role != f.role {
            return Err("a file is not in its role's folder".into());
        }
        if !paths.insert(f.path.to_lowercase()) {
            return Err("a path appears twice".into());
        }
        by_path.insert(f.path.as_str(), f);
        if f.sha256.len() != 64
            || !f
                .sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err("a file's sha256 is not 64 lower-case hex digits".into());
        }
        max_chars(&f.media_type, 127, "a file's media_type")?;
        actor(&f.created_by, "a file's created_by.id")?;
        opt_id(f.from.design_id.as_ref(), "a file's from.design_id")?;
        opt_id(f.from.job_id.as_ref(), "a file's from.job_id")?;
        at_least_one(f.from.version, "a file's from.version")?;
    }
    for p in &paths {
        let inside = p
            .match_indices('/')
            .skip(1)
            .any(|(i, _)| paths.contains(&p[..i]));
        if inside {
            return Err("a path is inside another file's path".into());
        }
    }

    let mut design_ids = HashSet::new();
    let mut version_ids = HashSet::new();
    let mut documents = HashSet::new();
    for d in &m.designs {
        id(&d.design_id, "a design's design_id")?;
        if !design_ids.insert(d.design_id.as_str()) {
            return Err("a design ID appears twice".into());
        }
        if !(1..=MAX_NAME_CHARS).contains(&chars(&d.name)) {
            return Err("a design's name must be 1 to 64 characters".into());
        }
        if d.versions.len() > MAX_VERSIONS {
            return Err("a design holds at most 200 versions".into());
        }
        let mut numbers = HashSet::new();
        for v in &d.versions {
            if !(1..=MAX_VERSIONS as u32).contains(&v.version) {
                return Err("a version number must be 1 to 200".into());
            }
            if !numbers.insert(v.version) {
                return Err("a version number appears twice in one design".into());
            }
            id(&v.version_id, "a version's version_id")?;
            if !version_ids.insert(v.version_id.as_str()) {
                return Err("a version ID appears twice".into());
            }
            max_chars(&v.change_summary, 500, "a version's change_summary")?;
            if check_path(&v.document)? != Role::Cad {
                return Err("a version's document is not in cad/".into());
            }
            if !by_path.contains_key(v.document.as_str()) {
                return Err("a version's document is not one of the project's files".into());
            }
            if !documents.insert(v.document.as_str()) {
                return Err("two versions name the same document".into());
            }
            actor(&v.created_by, "a version's created_by.id")?;
            if let Some(a) = &v.approved {
                max_chars(&a.by, 64, "a version's approved.by")?;
            }
        }
    }

    for j in &m.jobs {
        id(&j.job_id, "a job's job_id")?;
        max_chars(&j.name, 255, "a job's name")?;
        id(&j.printer_id, "a job's printer_id")?;
        if let Some(n) = &j.printer_name {
            max_chars(n, 64, "a job's printer_name")?;
        }
        max_chars(&j.state, 32, "a job's state")?;
        opt_id(j.design_id.as_ref(), "a job's design_id")?;
        opt_id(j.gcode_file_id.as_ref(), "a job's gcode_file_id")?;
        at_least_one(j.version, "a job's version")?;
        at_least_one(j.piece, "a job's piece")?;
    }

    let mut note_ids = HashSet::new();
    for n in &m.notes {
        id(&n.note_id, "a note's note_id")?;
        if !note_ids.insert(n.note_id.as_str()) {
            return Err("a note ID appears twice".into());
        }
        max_chars(&n.author.id, 64, "a note's author.id")?;
        max_chars(&n.author.name, 64, "a note's author.name")?;
        if !(1..=MAX_NOTE_CHARS).contains(&chars(&n.text)) {
            return Err("a note's text must be 1 to 1000 characters".into());
        }
    }
    Ok(())
}

/// Read a manifest: strict JSON, the schema, the cross-checks (module
/// docs). The error is the first problem, in words that never echo the
/// manifest's text.
pub fn parse(bytes: &[u8]) -> Result<Manifest, String> {
    if bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return Err("project.json is larger than 32 MiB".into());
    }
    let value = strict_json(bytes).map_err(|e| format!("project.json is {e}"))?;
    if !value.is_object() {
        return Err("project.json is not a JSON object".into());
    }
    let m: Manifest = serde_json::from_value(value).map_err(|e| {
        format!(
            "project.json does not match the schema: {}",
            plain(&e.to_string())
        )
    })?;
    validate(&m).map_err(|e| format!("project.json: {e}"))?;
    Ok(m)
}

/// serde's message (it names the field and what it expected, and may quote
/// a field name or an enum value from the text), cut short and kept to
/// plain characters so nothing odd from a file reaches a log or a screen.
fn plain(message: &str) -> String {
    message
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || " _-.,:`'()".contains(*c))
        .take(160)
        .collect()
}

/// The first checks of a design document (design-document.md, "Checking
/// and refusal", stage 1): UTF-8 JSON, at most 256 KiB, an object, no key
/// twice. The schema and semantic stages come with the design service
/// (P1-09), which owns the document's schema.
pub fn check_design_document(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() > 256 * 1024 {
        return Err("a design document is larger than 256 KiB".into());
    }
    let value = strict_json(bytes).map_err(|e| format!("a design document is {e}"))?;
    if !value.is_object() {
        return Err("a design document is not a JSON object".into());
    }
    Ok(())
}
