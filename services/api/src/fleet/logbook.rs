//! The printer logbook (ADR-0037; `printer-logbook.md`, printers-api spec
//! "Logbook"): a per-printer timeline kept by the person, by agents and by
//! detection, with `Did you…?` questions and the maintenance counters.
//!
//! The logbook holds **records, not settings**. An entry never changes a
//! setting, never sends anything to a printer, and nothing reads an entry's
//! text as an instruction or a credential. The set-up changes an entry
//! lists are settings versions (`fleet::setup`), shown here with Undo state.
//!
//! Who may change what (`printer-logbook.md`, "Who may change an entry"):
//! a person adds, edits, deletes and answers any entry (human-only routes);
//! an agent adds `told` and `suggested` entries, corrects only its own, and
//! records the person's answer, never deletes; detection only adds. Every
//! add, edit, delete and answer is written to the activity log with the
//! actor, the printer and the entry ID, never the text.

use refab_config::{Refusal, RefusalReason};
use refab_protocol::PrinterId;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::db::Tx;
use crate::error::ServiceError;
use crate::ids;
use crate::principal::{Person, PersonVia, Principal};
use crate::state::AppState;

/// Most entries a printer keeps (`printer-logbook.md`, "Retention").
pub const MAX_ENTRIES: i64 = 5000;
/// A repeat of the same detected event within this many seconds raises the
/// latest entry's count instead of adding one.
pub const REPEAT_WINDOW_S: i64 = 600;
/// Unanswered questions older than this stop being shown as questions.
pub const QUESTION_DAYS: i64 = 30;
/// The longest text, in characters.
pub const TEXT_MAX: usize = 500;

/// What an entry records (`printer-logbook.md`, "Entry").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Levelled.
    Levelled,
    /// Nozzle changed.
    NozzleChanged,
    /// Hotend or part replaced.
    PartReplaced,
    /// Filament loaded.
    FilamentLoaded,
    /// Filament unloaded.
    FilamentUnloaded,
    /// Bed surface changed.
    BedSurfaceChanged,
    /// Cleaned.
    Cleaned,
    /// Calibrated.
    Calibrated,
    /// Firmware updated.
    FirmwareUpdated,
    /// Moved.
    Moved,
    /// Problem.
    Problem,
    /// Maintenance.
    Maintenance,
    /// Note.
    Note,
    /// Set-up changed: the server writes it for a set-up change that came
    /// with no entry of its own. Nobody picks it.
    SetupChanged,
}

impl Kind {
    fn as_str(self) -> String {
        serde_json::to_value(self)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default()
    }

    fn parse(s: &str) -> Result<Kind, ServiceError> {
        serde_json::from_value(Value::String(s.to_owned()))
            .map_err(|_| ServiceError::Internal(format!("stored kind {s} is unknown")))
    }
}

/// Where an entry came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// A person, in the app or the window.
    Person,
    /// An agent, recording what the person said.
    Told,
    /// Detection, from the printer's read-only reports.
    Detected,
    /// An agent's inference, not confirmed.
    Suggested,
}

impl Source {
    fn as_str(self) -> &'static str {
        match self {
            Source::Person => "person",
            Source::Told => "told",
            Source::Detected => "detected",
            Source::Suggested => "suggested",
        }
    }
}

/// Who wrote an entry or an answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Author {
    /// `person`, `agent` or `detection`.
    pub kind: String,
    /// `tray`, `phone:<id>`, the agent's grant ID, or `detection`.
    pub id: String,
    /// The tray, the phone, the agent's grant name (`Assistant`), or
    /// `Detected`.
    pub name: String,
}

impl Author {
    /// A person, as the tray or a phone.
    pub fn person(person: &Person) -> Self {
        Author {
            kind: "person".into(),
            id: person.via().actor_id(),
            name: match person.via() {
                PersonVia::Tray => "Tray".into(),
                PersonVia::Phone(_) => "Phone".into(),
            },
        }
    }

    /// Detection.
    pub fn detection() -> Self {
        Author {
            kind: "detection".into(),
            id: "detection".into(),
            name: "Detected".into(),
        }
    }

    /// The author for a principal: a person, or an agent by its grant name.
    pub async fn of(tx: &mut Tx, who: &Principal) -> Result<Self, ServiceError> {
        Ok(match who {
            Principal::Person(p) => Author::person(p),
            Principal::Agent(a) => {
                let name = crate::grants::get(tx, a.agent_id())
                    .await?
                    .map_or_else(|| "Agent".to_owned(), |g| g.grant.name);
                Author {
                    kind: "agent".into(),
                    id: a.agent_id().to_string(),
                    name,
                }
            }
        })
    }
}

/// What detection saw.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Detected {
    /// The event, e.g. `mesh_changed`.
    pub event: String,
    /// A short machine-readable detail; never a secret, never a whole mesh.
    pub detail: Value,
    /// How many times it was seen in a row.
    pub count: u32,
}

/// A `Did you…?` question.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Question {
    /// The question, e.g. `Did you relevel?`.
    pub text: String,
    /// The kind a `Yes` makes the entry; `None` keeps its kind.
    pub yes_kind: Option<Kind>,
}

/// Yes or no.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum YesNo {
    /// Yes.
    Yes,
    /// No.
    No,
}

/// An answer to a question.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Answer {
    /// Yes or no.
    pub answer: YesNo,
    /// Who recorded it.
    pub by: Author,
    /// When.
    pub at: i64,
}

/// The last edit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Edited {
    /// Who.
    pub by: Author,
    /// When.
    pub at: i64,
}

/// One key a settings version wrote, with Undo state (`SetupWrite`).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SetupWrite {
    /// The version.
    pub version: i64,
    /// The key.
    pub key: String,
    /// Its value in the layer before (`null` when unset).
    pub before: Value,
    /// Its value after (`null` when unset).
    pub after: Value,
    /// The person undid that version.
    pub undone: bool,
}

/// A logbook entry, as the routes and `get_printer_log` serve it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LogEntry {
    /// `pev_…`.
    pub entry_id: String,
    /// `prn_…`.
    pub printer_id: String,
    /// When it happened, Unix seconds.
    pub at: i64,
    /// When Refab stored it.
    pub recorded_at: i64,
    /// What it records.
    pub kind: Kind,
    /// A short line: data, never an instruction.
    pub text: String,
    /// Where it came from.
    pub source: Source,
    /// Who wrote it.
    pub author: Author,
    /// For a detected entry.
    pub detected: Option<Detected>,
    /// A `Did you…?` question, open or answered.
    pub question: Option<Question>,
    /// The answer.
    pub answer: Option<Answer>,
    /// The settings versions this entry caused.
    pub changes: Vec<SetupWrite>,
    /// The last edit.
    pub edited: Option<Edited>,
}

impl LogEntry {
    /// Does it count for the maintenance counters: the person's or told, or
    /// detected or suggested and answered `Yes`.
    pub fn counts(&self) -> bool {
        match self.source {
            Source::Person | Source::Told => true,
            Source::Detected | Source::Suggested => {
                self.answer.as_ref().is_some_and(|a| a.answer == YesNo::Yes)
            }
        }
    }

    /// Is its question open (asked, unanswered, not older than 30 days)?
    pub fn question_open(&self, now: i64) -> bool {
        self.question.is_some()
            && self.answer.is_none()
            && self.recorded_at >= now - QUESTION_DAYS * 86_400
    }
}

/// A new entry to store.
#[derive(Clone, Debug)]
pub struct NewEntry {
    /// The printer.
    pub printer: PrinterId,
    /// When it happened.
    pub at: i64,
    /// What.
    pub kind: Kind,
    /// The line.
    pub text: String,
    /// Where from.
    pub source: Source,
    /// Who.
    pub author: Author,
    /// For detection.
    pub detected: Option<Detected>,
    /// A question.
    pub question: Option<Question>,
}

fn invalid(key: &str, why: impl Into<String>) -> ServiceError {
    ServiceError::Refused(Refusal::new(key, RefusalReason::InvalidValue(why.into())))
}

fn check_text(text: &str) -> Result<(), ServiceError> {
    if text.chars().count() > TEXT_MAX {
        return Err(invalid("text", "the text is longer than 500 characters"));
    }
    Ok(())
}

fn to_json<T: Serialize>(v: &T) -> Result<String, ServiceError> {
    serde_json::to_string(v).map_err(ServiceError::internal)
}

fn opt_json<T: Serialize>(v: &Option<T>) -> Result<Option<String>, ServiceError> {
    v.as_ref().map(to_json).transpose()
}

fn parse_opt<T: for<'de> Deserialize<'de>>(text: Option<String>) -> Option<T> {
    text.and_then(|t| serde_json::from_str(&t).ok())
}

/// When the printer was added (the earliest `at` an entry may have).
async fn printer_added_at(tx: &mut Tx, printer: &PrinterId) -> Result<i64, ServiceError> {
    let row: Option<(i64,)> =
        sqlx::query_as("SELECT created_at FROM printers WHERE printer_id = ?")
            .bind(printer.as_str())
            .fetch_optional(&mut **tx)
            .await?;
    row.map(|(t,)| t).ok_or(ServiceError::NotFound("printer"))
}

/// A printer that is on this install now (adding and changing entries).
async fn live_printer(tx: &mut Tx, printer: &PrinterId) -> Result<(), ServiceError> {
    let row: Option<(String,)> = sqlx::query_as(
        "SELECT printer_id FROM printers WHERE printer_id = ? AND removed_at IS NULL",
    )
    .bind(printer.as_str())
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|_| ()).ok_or(ServiceError::NotFound("printer"))
}

/// `at` must not be in the future nor before the printer was added.
async fn check_at(tx: &mut Tx, printer: &PrinterId, at: i64, now: i64) -> Result<(), ServiceError> {
    if at > now {
        return Err(invalid("at", "the time is in the future"));
    }
    if at < printer_added_at(tx, printer).await? {
        return Err(invalid("at", "the time is before the printer was added"));
    }
    Ok(())
}

/// Store a new entry; returns its ID. Keeps at most [`MAX_ENTRIES`] per
/// printer: past that, the oldest detected entries with no open question go
/// first, then the oldest of any other kind.
pub async fn insert(tx: &mut Tx, e: &NewEntry, now: i64) -> Result<String, ServiceError> {
    check_text(&e.text)?;
    let entry_id = ids::new_id("pev");
    sqlx::query(
        "INSERT INTO printer_log (entry_id, printer_id, at, recorded_at, kind, text, source,
                                  author, detected, question, answer, edited)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, NULL, NULL)",
    )
    .bind(&entry_id)
    .bind(e.printer.as_str())
    .bind(e.at)
    .bind(now)
    .bind(e.kind.as_str())
    .bind(&e.text)
    .bind(e.source.as_str())
    .bind(to_json(&e.author)?)
    .bind(opt_json(&e.detected)?)
    .bind(opt_json(&e.question)?)
    .execute(&mut **tx)
    .await?;
    trim(tx, &e.printer, now).await?;
    Ok(entry_id)
}

async fn trim(tx: &mut Tx, printer: &PrinterId, now: i64) -> Result<(), ServiceError> {
    let open_since = now - QUESTION_DAYS * 86_400;
    // First the oldest detected entries with no open question, then the
    // oldest of any kind.
    for only_detected in [true, false] {
        let (count,): (i64,) =
            sqlx::query_as("SELECT count(*) FROM printer_log WHERE printer_id = ?")
                .bind(printer.as_str())
                .fetch_one(&mut **tx)
                .await?;
        let over = count - MAX_ENTRIES;
        if over <= 0 {
            break;
        }
        sqlx::query(
            "DELETE FROM printer_log WHERE entry_id IN (
                 SELECT entry_id FROM printer_log WHERE printer_id = ?1
                   AND (?4 = 0 OR (source = 'detected'
                        AND NOT (question IS NOT NULL AND answer IS NULL AND recorded_at >= ?3)))
                 ORDER BY at, entry_id LIMIT ?2)",
        )
        .bind(printer.as_str())
        .bind(over)
        .bind(open_since)
        .bind(i64::from(only_detected))
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

type Row = (
    String,
    String,
    i64,
    i64,
    String,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

macro_rules! select {
    ($rest:literal) => {
        concat!(
            "SELECT entry_id, printer_id, at, recorded_at, kind, text, source, author,
                    detected, question, answer, edited
             FROM printer_log ",
            $rest
        )
    };
}

async fn from_row(tx: &mut Tx, r: Row) -> Result<LogEntry, ServiceError> {
    let (entry_id, printer_id, at, recorded_at, kind, text, source, author, det, q, a, ed) = r;
    let source = match source.as_str() {
        "person" => Source::Person,
        "told" => Source::Told,
        "detected" => Source::Detected,
        _ => Source::Suggested,
    };
    let changes = crate::fleet::setup::entry_changes(tx, &printer_id, &entry_id).await?;
    Ok(LogEntry {
        entry_id,
        printer_id,
        at,
        recorded_at,
        kind: Kind::parse(&kind)?,
        text,
        source,
        author: serde_json::from_str(&author).map_err(ServiceError::internal)?,
        detected: parse_opt(det),
        question: parse_opt(q),
        answer: parse_opt(a),
        changes,
        edited: parse_opt(ed),
    })
}

/// One entry by its ID, if it exists.
pub async fn load(tx: &mut Tx, entry_id: &str) -> Result<Option<LogEntry>, ServiceError> {
    let row: Option<Row> = sqlx::query_as(select!("WHERE entry_id = ?"))
        .bind(entry_id)
        .fetch_optional(&mut **tx)
        .await?;
    match row {
        Some(r) => Ok(Some(from_row(tx, r).await?)),
        None => Ok(None),
    }
}

/// One entry of `printer` (an entry of another printer is not found).
async fn load_of(
    tx: &mut Tx,
    printer: &PrinterId,
    entry_id: &str,
) -> Result<LogEntry, ServiceError> {
    match load(tx, entry_id).await? {
        Some(e) if e.printer_id == printer.as_str() => Ok(e),
        _ => Err(ServiceError::NotFound("logbook entry")),
    }
}

/// The filters of a logbook read.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct LogFilter {
    /// Only these kinds.
    #[serde(default)]
    pub kinds: Vec<Kind>,
    /// Only these sources.
    #[serde(default)]
    pub sources: Vec<Source>,
    /// Only entries with an open question.
    #[serde(default)]
    pub open_questions: bool,
    /// Entries older than this one.
    #[serde(default)]
    pub before: Option<String>,
    /// At most this many (1–200, default 50).
    #[serde(default)]
    pub limit: Option<u32>,
}

/// The maintenance counters (`printer-logbook.md`, "Counters").
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Counters {
    /// Finished jobs since the latest counted `levelled` entry.
    pub prints_since_levelling: Option<i64>,
    /// Printing hours since the latest counted `nozzle_changed` entry.
    pub nozzle_hours: Option<f64>,
    /// Finished jobs since the latest counted `nozzle_changed` entry.
    pub prints_since_nozzle_change: Option<i64>,
    /// Days since the latest counted `cleaned` entry.
    pub days_since_cleaned: Option<i64>,
}

/// A page of a printer's logbook.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LogPage {
    /// Newest first.
    pub entries: Vec<LogEntry>,
    /// The counters.
    pub counters: Counters,
    /// Reminders due: `relevel`, `nozzle`.
    pub due: Vec<&'static str>,
    /// The `before` of the next page, or `null`.
    pub next_before: Option<String>,
}

/// Every entry of a printer, newest first.
async fn all_entries(tx: &mut Tx, printer: &PrinterId) -> Result<Vec<LogEntry>, ServiceError> {
    let rows: Vec<Row> = sqlx::query_as(select!(
        "WHERE printer_id = ? ORDER BY at DESC, entry_id DESC"
    ))
    .bind(printer.as_str())
    .fetch_all(&mut **tx)
    .await?;
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        out.push(from_row(tx, r).await?);
    }
    Ok(out)
}

/// Jobs on `printer` that finished (completed or failed) after `since`.
async fn finished_since(tx: &mut Tx, printer: &PrinterId, since: i64) -> Result<i64, ServiceError> {
    let (n,): (i64,) = sqlx::query_as(
        "SELECT count(*) FROM job_transitions t JOIN jobs j ON j.job_id = t.job_id
         WHERE j.printer_id = ? AND t.to_state IN ('completed', 'failed') AND t.at > ?",
    )
    .bind(printer.as_str())
    .bind(since)
    .fetch_one(&mut **tx)
    .await?;
    Ok(n)
}

/// The counters, from the logbook and the job history.
pub async fn counters(
    tx: &mut Tx,
    printer: &PrinterId,
    entries: &[LogEntry],
    now: i64,
) -> Result<Counters, ServiceError> {
    let added = printer_added_at(tx, printer).await?;
    let latest = |kind: Kind| {
        entries
            .iter()
            .filter(|e| e.kind == kind && e.counts())
            .map(|e| e.at)
            .max()
    };
    let levelled = latest(Kind::Levelled).unwrap_or(added);
    let nozzle = latest(Kind::NozzleChanged).unwrap_or(added);
    let prints_since_levelling = finished_since(tx, printer, levelled).await?;
    let prints_since_nozzle_change = finished_since(tx, printer, nozzle).await?;
    // Printing time: from each move into `printing` to the job's next
    // transition (or now, while it prints).
    let rows: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT t.job_id, t.to_state, t.at FROM job_transitions t JOIN jobs j ON j.job_id = t.job_id
         WHERE j.printer_id = ? ORDER BY t.job_id, t.seq",
    )
    .bind(printer.as_str())
    .fetch_all(&mut **tx)
    .await?;
    let mut seconds = 0i64;
    let mut printing: Option<(String, i64)> = None;
    for (job, state, at) in rows {
        if let Some((pj, from)) = printing.take() {
            let until = if pj == job { at } else { now };
            seconds += (until.min(now) - from.max(nozzle)).max(0);
        }
        if state == "printing" {
            printing = Some((job, at));
        }
    }
    if let Some((_, from)) = printing {
        seconds += (now - from.max(nozzle)).max(0);
    }
    let nozzle_hours = (seconds as f64 / 360.0).round() / 10.0;
    let days_since_cleaned = latest(Kind::Cleaned).map(|t| (now - t).max(0) / 86_400);
    Ok(Counters {
        prints_since_levelling: Some(prints_since_levelling),
        nozzle_hours: Some(nozzle_hours),
        prints_since_nozzle_change: Some(prints_since_nozzle_change),
        days_since_cleaned,
    })
}

/// The reminders due, from the counters and the printer's reminder settings.
async fn due(
    tx: &mut Tx,
    printer: &PrinterId,
    c: &Counters,
) -> Result<Vec<&'static str>, ServiceError> {
    let mut out = Vec::new();
    let doc = match crate::config::get(tx, &crate::config::Target::Printer(printer.clone())).await {
        Ok(doc) => doc,
        // A removed printer keeps its logbook; it has no reminders.
        Err(ServiceError::NotFound(_)) => return Ok(out),
        Err(e) => return Err(e),
    };
    let m = &doc.resolved["maintenance"];
    if let (Some(every), Some(n)) = (m["relevel_every_prints"].as_i64(), c.prints_since_levelling)
        && n >= every
    {
        out.push("relevel");
    }
    if let (Some(every), Some(h)) = (m["nozzle_hours_reminder"].as_f64(), c.nozzle_hours)
        && h >= every
    {
        out.push("nozzle");
    }
    Ok(out)
}

/// A page of a printer's logbook, with the counters and the reminders due.
pub async fn page(
    tx: &mut Tx,
    printer: &PrinterId,
    filter: &LogFilter,
    now: i64,
) -> Result<LogPage, ServiceError> {
    printer_added_at(tx, printer).await?;
    let all = all_entries(tx, printer).await?;
    let counters = counters(tx, printer, &all, now).await?;
    let due = due(tx, printer, &counters).await?;
    let limit = filter.limit.unwrap_or(50).clamp(1, 200) as usize;
    let start = match &filter.before {
        Some(b) => match all.iter().position(|e| &e.entry_id == b) {
            Some(i) => i + 1,
            None => return Err(ServiceError::NotFound("logbook entry")),
        },
        None => 0,
    };
    let matching: Vec<LogEntry> = all[start..]
        .iter()
        .filter(|e| filter.kinds.is_empty() || filter.kinds.contains(&e.kind))
        .filter(|e| filter.sources.is_empty() || filter.sources.contains(&e.source))
        .filter(|e| !filter.open_questions || e.question_open(now))
        .cloned()
        .collect();
    let next_before = (matching.len() > limit).then(|| matching[limit - 1].entry_id.clone());
    let entries = matching.into_iter().take(limit).collect();
    Ok(LogPage {
        entries,
        counters,
        due,
        next_before,
    })
}

// --- The services ------------------------------------------------------------

/// Read a printer's logbook. Anyone with `view` who reaches the printer; a
/// printer an agent does not reach is not found.
pub async fn get_log(
    app: &AppState,
    who: &Principal,
    printer: &PrinterId,
    filter: &LogFilter,
) -> Result<LogPage, ServiceError> {
    if !who.reaches(printer) {
        return Err(ServiceError::NotFound("printer"));
    }
    let now = crate::db::ts(app.clock.now());
    let mut tx = app.db.read().await?;
    let page = page(&mut tx, printer, filter, now).await?;
    tx.rollback().await?;
    Ok(page)
}

async fn log_activity(
    tx: &mut Tx,
    who: ActorRef,
    action: &'static str,
    printer: &PrinterId,
    entry_id: &str,
) -> Result<(), ServiceError> {
    activity::record(
        tx,
        Entry::new(who, action, Outcome::Ok)
            .printer(printer)
            .subject(entry_id.to_owned()),
    )
    .await?;
    Ok(())
}

/// A person's `Log a change` (`POST /v1/printers/{id}/log`).
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PersonAdd {
    /// Any kind but `setup_changed`.
    pub kind: Kind,
    /// An optional line.
    #[serde(default)]
    pub text: Option<String>,
    /// An optional earlier time.
    #[serde(default)]
    pub at: Option<i64>,
}

/// A person's edit (`PATCH /v1/printers/{id}/log/{entry_id}`).
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntryEdit {
    /// A new kind (not `setup_changed`).
    #[serde(default)]
    pub kind: Option<Kind>,
    /// A new line.
    #[serde(default)]
    pub text: Option<String>,
    /// A new time.
    #[serde(default)]
    pub at: Option<i64>,
}

fn pickable(kind: Kind) -> Result<(), ServiceError> {
    if kind == Kind::SetupChanged {
        return Err(invalid(
            "kind",
            "setup_changed is written by Refab, not picked",
        ));
    }
    Ok(())
}

/// Add a person's entry.
pub async fn add_as_person(
    app: &AppState,
    person: &Person,
    printer: &PrinterId,
    req: PersonAdd,
) -> Result<LogEntry, ServiceError> {
    pickable(req.kind)?;
    let now = crate::db::ts(app.clock.now());
    let mut tx = app.db.write().await?;
    live_printer(&mut tx, printer).await?;
    let at = req.at.unwrap_or(now);
    check_at(&mut tx, printer, at, now).await?;
    let id = insert(
        &mut tx,
        &NewEntry {
            printer: printer.clone(),
            at,
            kind: req.kind,
            text: req.text.unwrap_or_default(),
            source: Source::Person,
            author: Author::person(person),
            detected: None,
            question: None,
        },
        now,
    )
    .await?;
    log_activity(
        &mut tx,
        ActorRef::from(person),
        "printer.log_added",
        printer,
        &id,
    )
    .await?;
    let entry = load_of(&mut tx, printer, &id).await?;
    tx.commit().await?;
    Ok(entry)
}

async fn apply_edit(
    tx: &mut Tx,
    entry: &LogEntry,
    edit: &EntryEdit,
    by: &Author,
    now: i64,
) -> Result<(), ServiceError> {
    if let Some(k) = edit.kind {
        pickable(k)?;
    }
    if let Some(t) = &edit.text {
        check_text(t)?;
    }
    let printer = PrinterId::parse(&entry.printer_id).map_err(ServiceError::internal)?;
    if let Some(at) = edit.at {
        check_at(tx, &printer, at, now).await?;
    }
    let edited = Edited {
        by: by.clone(),
        at: now,
    };
    sqlx::query("UPDATE printer_log SET kind = ?, text = ?, at = ?, edited = ? WHERE entry_id = ?")
        .bind(edit.kind.unwrap_or(entry.kind).as_str())
        .bind(edit.text.as_deref().unwrap_or(&entry.text))
        .bind(edit.at.unwrap_or(entry.at))
        .bind(to_json(&edited)?)
        .bind(&entry.entry_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Edit any entry, as a person. Never changes source, author, detection or
/// changes.
pub async fn edit_as_person(
    app: &AppState,
    person: &Person,
    printer: &PrinterId,
    entry_id: &str,
    edit: EntryEdit,
) -> Result<LogEntry, ServiceError> {
    let now = crate::db::ts(app.clock.now());
    let mut tx = app.db.write().await?;
    let entry = load_of(&mut tx, printer, entry_id).await?;
    apply_edit(&mut tx, &entry, &edit, &Author::person(person), now).await?;
    log_activity(
        &mut tx,
        ActorRef::from(person),
        "printer.log_edited",
        printer,
        entry_id,
    )
    .await?;
    let entry = load_of(&mut tx, printer, entry_id).await?;
    tx.commit().await?;
    Ok(entry)
}

/// Delete any entry, as a person. Its settings changes are not undone
/// (Undo is separate, on each change).
pub async fn delete_as_person(
    app: &AppState,
    person: &Person,
    printer: &PrinterId,
    entry_id: &str,
) -> Result<(), ServiceError> {
    let mut tx = app.db.write().await?;
    load_of(&mut tx, printer, entry_id).await?;
    sqlx::query("DELETE FROM printer_log WHERE entry_id = ?")
        .bind(entry_id)
        .execute(&mut *tx)
        .await?;
    log_activity(
        &mut tx,
        ActorRef::from(person),
        "printer.log_deleted",
        printer,
        entry_id,
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

async fn apply_answer(
    tx: &mut Tx,
    entry: &LogEntry,
    answer: YesNo,
    by: Author,
    now: i64,
) -> Result<(), ServiceError> {
    let Some(q) = &entry.question else {
        return Err(ServiceError::Conflict {
            code: "no_question",
            message: "this entry has no question".into(),
        });
    };
    // `Yes` makes the entry the question's kind (a suggested entry keeps
    // its own); `No` changes nothing else. Neither changes a setting.
    let kind = match (answer, q.yes_kind) {
        (YesNo::Yes, Some(k)) => k,
        _ => entry.kind,
    };
    let answer = Answer {
        answer,
        by,
        at: now,
    };
    sqlx::query("UPDATE printer_log SET kind = ?, answer = ? WHERE entry_id = ?")
        .bind(kind.as_str())
        .bind(to_json(&answer)?)
        .bind(&entry.entry_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Answer an entry's question, as a person (a tap on `Yes` or `No`). An
/// answered one is replaced.
pub async fn answer_as_person(
    app: &AppState,
    person: &Person,
    printer: &PrinterId,
    entry_id: &str,
    answer: YesNo,
) -> Result<LogEntry, ServiceError> {
    let now = crate::db::ts(app.clock.now());
    let mut tx = app.db.write().await?;
    let entry = load_of(&mut tx, printer, entry_id).await?;
    apply_answer(&mut tx, &entry, answer, Author::person(person), now).await?;
    log_activity(
        &mut tx,
        ActorRef::from(person),
        "printer.log_answered",
        printer,
        entry_id,
    )
    .await?;
    let entry = load_of(&mut tx, printer, entry_id).await?;
    tx.commit().await?;
    Ok(entry)
}

/// `log_printer_event`'s three ways (mcp-tools spec): add, correct, answer.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogEvent {
    /// Add: the printer.
    #[serde(default)]
    pub printer_id: Option<PrinterId>,
    /// Correct or answer: the entry.
    #[serde(default)]
    pub entry_id: Option<String>,
    /// Add or correct: the kind.
    #[serde(default)]
    pub kind: Option<Kind>,
    /// Add: `told` or `suggested`.
    #[serde(default)]
    pub source: Option<Source>,
    /// Add or correct: the line.
    #[serde(default)]
    pub text: Option<String>,
    /// Add or correct: when.
    #[serde(default)]
    pub at: Option<i64>,
    /// Answer: the person's reply.
    #[serde(default)]
    pub answer: Option<YesNo>,
}

fn bad(why: &str) -> ServiceError {
    ServiceError::BadRequest(why.into())
}

/// An agent writes to a logbook (`log_printer_event`): adds a `told` or
/// `suggested` entry, corrects one of its own, or records the person's
/// answer to a question. The entry's printer must be in its allow-list.
pub async fn log_event(
    app: &AppState,
    who: &Principal,
    ev: LogEvent,
) -> Result<LogEntry, ServiceError> {
    let now = crate::db::ts(app.clock.now());
    let mut tx = app.db.write().await?;
    let author = Author::of(&mut tx, who).await?;
    let (printer, id, action) = match (&ev.printer_id, &ev.entry_id, ev.answer) {
        (Some(p), None, None) => {
            let (Some(kind), Some(source)) = (ev.kind, ev.source) else {
                return Err(bad("add needs printer_id, kind and source"));
            };
            pickable(kind)?;
            if !matches!(source, Source::Told | Source::Suggested) {
                return Err(bad("an agent's source is told or suggested"));
            }
            if !who.reaches(p) {
                return Err(not_allowed(p));
            }
            live_printer(&mut tx, p).await?;
            let at = ev.at.unwrap_or(now);
            check_at(&mut tx, p, at, now).await?;
            let question = (source == Source::Suggested).then(|| Question {
                text: "Did this happen?".into(),
                yes_kind: None,
            });
            let id = insert(
                &mut tx,
                &NewEntry {
                    printer: p.clone(),
                    at,
                    kind,
                    text: ev.text.clone().unwrap_or_default(),
                    source,
                    author,
                    detected: None,
                    question,
                },
                now,
            )
            .await?;
            (p.clone(), id, "printer.log_added")
        }
        (None, Some(e), answer) => {
            let entry = load(&mut tx, e)
                .await?
                .ok_or(ServiceError::NotFound("logbook entry"))?;
            let p = PrinterId::parse(&entry.printer_id).map_err(ServiceError::internal)?;
            if !who.reaches(&p) {
                return Err(not_allowed(&p));
            }
            match answer {
                Some(a) => {
                    if ev.kind.is_some()
                        || ev.text.is_some()
                        || ev.at.is_some()
                        || ev.source.is_some()
                    {
                        return Err(bad("an answer takes only entry_id and answer"));
                    }
                    apply_answer(&mut tx, &entry, a, author, now).await?;
                    (p, entry.entry_id, "printer.log_answered")
                }
                None => {
                    if ev.source.is_some() {
                        return Err(bad("a correction cannot change the source"));
                    }
                    if ev.kind.is_none() && ev.text.is_none() && ev.at.is_none() {
                        return Err(bad("a correction needs kind, text or at"));
                    }
                    if entry.author.kind != "agent" || entry.author.id != author.id {
                        return Err(ServiceError::Forbidden {
                            code: "not_your_entry",
                            message: "an agent corrects only its own entries; the person can edit this one in the app".into(),
                        });
                    }
                    let edit = EntryEdit {
                        kind: ev.kind,
                        text: ev.text.clone(),
                        at: ev.at,
                    };
                    apply_edit(&mut tx, &entry, &edit, &author, now).await?;
                    (p, entry.entry_id, "printer.log_edited")
                }
            }
        }
        _ => {
            return Err(bad(
                "give printer_id to add, or entry_id to correct or answer",
            ));
        }
    };
    log_activity(&mut tx, ActorRef::from(who), action, &printer, &id).await?;
    let entry = load_of(&mut tx, &printer, &id).await?;
    tx.commit().await?;
    Ok(entry)
}

fn not_allowed(p: &PrinterId) -> ServiceError {
    ServiceError::Forbidden {
        code: "printer_not_allowed",
        message: format!("printer {p} is not in this agent's printer allow-list"),
    }
}

// --- Detection -----------------------------------------------------------------

/// Write a detected entry, or raise the count of the latest one when the
/// same event was seen within 10 minutes with no other entry in between.
pub async fn detected(
    tx: &mut Tx,
    printer: &PrinterId,
    event: &str,
    detail: Value,
    now: i64,
) -> Result<String, ServiceError> {
    let (kind, question) = match event {
        "firmware_changed" => (Kind::FirmwareUpdated, None),
        "mesh_changed" => (Kind::Note, Some(("Did you relevel?", Kind::Levelled))),
        "probe_offset_changed" => (
            Kind::Note,
            Some(("Did you adjust the probe?", Kind::Calibrated)),
        ),
        "steps_changed" => (
            Kind::Note,
            Some(("Did you calibrate the extruder?", Kind::Calibrated)),
        ),
        "filament_runout" => (
            Kind::Problem,
            Some(("Did you load new filament?", Kind::FilamentLoaded)),
        ),
        "firmware_stopped_print" => (Kind::Problem, None),
        _ => (Kind::Note, None),
    };
    let latest: Option<Row> = sqlx::query_as(select!(
        "WHERE printer_id = ? ORDER BY recorded_at DESC, entry_id DESC LIMIT 1"
    ))
    .bind(printer.as_str())
    .fetch_optional(&mut **tx)
    .await?;
    if let Some(r) = latest {
        let e = from_row(tx, r).await?;
        if let Some(mut d) = e.detected.clone()
            && d.event == event
            && e.recorded_at >= now - REPEAT_WINDOW_S
        {
            d.count += 1;
            d.detail = detail;
            sqlx::query("UPDATE printer_log SET detected = ? WHERE entry_id = ?")
                .bind(to_json(&d)?)
                .bind(&e.entry_id)
                .execute(&mut **tx)
                .await?;
            return Ok(e.entry_id);
        }
    }
    let text = match event {
        "firmware_changed" => "New firmware detected",
        "mesh_changed" => "The saved bed mesh changed",
        "probe_offset_changed" => "The probe offset changed",
        "steps_changed" => "Steps per mm changed",
        "limits_changed" => "Feed rate, acceleration or build volume limits changed",
        "new_port" => "Seen on a different port",
        "power_cycle" => "The printer restarted",
        "filament_runout" => "Filament ran out",
        "firmware_stopped_print" => "The printer stopped a print itself",
        _ => "",
    };
    let id = insert(
        tx,
        &NewEntry {
            printer: printer.clone(),
            at: now,
            kind,
            text: text.into(),
            source: Source::Detected,
            author: Author::detection(),
            detected: Some(Detected {
                event: event.into(),
                detail,
                count: 1,
            }),
            question: question.map(|(text, k)| Question {
                text: text.into(),
                yes_kind: Some(k),
            }),
        },
        now,
    )
    .await?;
    activity::record(
        tx,
        Entry::new(ActorRef::system(), "printer.log_added", Outcome::Ok)
            .printer(printer)
            .subject(id.clone())
            .detail(json!({"detected": event})),
    )
    .await?;
    Ok(id)
}

/// The detected events between two stored capability views (the printer
/// layer's `capabilities.*` before and after a report). The first report
/// (no firmware stored yet) sets the baseline: no event.
pub fn capability_events(before: &Value, after: &Value) -> Vec<(&'static str, Value)> {
    let cap = |v: &Value, k: &str| {
        v.get(format!("capabilities.{k}"))
            .cloned()
            .unwrap_or(Value::Null)
    };
    if cap(before, "firmware").is_null() {
        return Vec::new();
    }
    let changed = |keys: &[&str]| -> Option<Value> {
        let mut detail = serde_json::Map::new();
        for k in keys {
            let (old, new) = (cap(before, k), cap(after, k));
            if old != new {
                detail.insert((*k).to_owned(), json!({"old": old, "new": new}));
            }
        }
        (!detail.is_empty()).then_some(Value::Object(detail))
    };
    let mut out = Vec::new();
    for (event, keys) in [
        ("firmware_changed", &["firmware", "firmware_version"][..]),
        ("mesh_changed", &["mesh_saved"][..]),
        ("probe_offset_changed", &["probe_offset_mm"][..]),
        (
            "limits_changed",
            &["max_feedrate_mm_s", "max_accel_mm_s2", "build_volume_mm"][..],
        ),
    ] {
        if let Some(d) = changed(keys) {
            out.push((event, d));
        }
    }
    out
}
