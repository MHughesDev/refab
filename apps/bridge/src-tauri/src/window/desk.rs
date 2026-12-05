//! The W-04 pages' commands that do more than one request, or move a file
//! (`desktop-app.md`, "Jobs", "Activity", "Settings"; W-04):
//!
//! - [`print_file`] and [`print_again`]: upload (for a new file), create the
//!   job (`POST /v1/jobs`) and ask for approval
//!   (`POST /v1/jobs/{job_id}/request-print`), exactly as the Assistant
//!   would. Nothing here approves, confirms the bed or skips a check: the
//!   approval waits in `Needs your OK` (rule 1; safety-policy.md).
//! - [`back_up`] and [`restore_backup`]: the archive streamed between the
//!   file the person chose and the server (`jobs-api.md`, "Back-up and
//!   restore").
//! - [`export_activity`]: the activity log as CSV.
//! - [`set_openai_compatible_api_key`]: the key goes with the saved
//!   address's origin, read here; never through the web view or a log.
//!
//! Every call here comes from a command the shell checked the press for.

use std::path::Path;
use std::time::Duration;

use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use super::projects::{answer_error, checked_id, refuse, server_down, unreachable};
use crate::commands::UiError;
use crate::http::TrayClient;
use refab_bridge_core::protocol::Secret;

/// The largest file `Print a file` uploads (the server's own limit).
pub const MAX_PRINT_FILE: u64 = 256 * 1024 * 1024;

/// How long `Print a file` waits for a model to be sliced before it asks
/// for approval; after that the job stays `ready` on the Jobs page.
pub const SLICE_WAIT: Duration = Duration::from_secs(15 * 60);

/// The job states a job ends in (`job-lifecycle.md`).
const FINAL: &[&str] = &["completed", "failed", "cancelled", "not_delivered"];

/// The file kind `POST /v1/files` stores a chosen file as, by extension.
pub fn print_kind(name: &str) -> Option<&'static str> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    match ext.as_str() {
        "gcode" | "gco" | "g" | "bgcode" => Some("gcode"),
        "stl" | "3mf" | "obj" => Some("mesh"),
        "step" | "stp" => Some("cad"),
        _ => None,
    }
}

/// Percent-encode a query value (RFC 3986 unreserved characters kept).
pub fn query_value(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// One JSON request; the answer's body on a 2xx, the server's refusal
/// otherwise. An answer that holds the tray credential is withheld.
async fn call(
    client: &TrayClient,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> Result<Value, UiError> {
    let (status, bytes) = client
        .raw(method, path, body.map(|b| b.to_string().into_bytes()))
        .await
        .map_err(|_| refuse("server_down", "The Refab server on this PC did not answer."))?;
    if client.holds_credential(&bytes) {
        tracing::error!("an answer held the tray credential: withheld");
        return Err(refuse("bad_answer", "The server's answer was withheld."));
    }
    if !(200..300).contains(&status) {
        return Err(answer_error(status, &bytes));
    }
    serde_json::from_slice(&bytes)
        .map_err(|_| refuse("bad_answer", "The server's answer did not parse."))
}

fn job_of(answer: &Value) -> Result<&Value, UiError> {
    answer
        .get("job")
        .filter(|j| j.get("job_id").and_then(Value::as_str).is_some())
        .ok_or_else(|| refuse("bad_answer", "The server's answer did not parse."))
}

fn str_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// Create the job for `file_id` on `printer_id` and ask for approval. A
/// model is sliced first: the approval is asked once it is `ready`, within
/// `wait` (polled every `poll`). Returns the job as the server last
/// answered it, usually `awaiting_approval`.
async fn create_and_request(
    client: &TrayClient,
    printer_id: &str,
    file_id: &str,
    name: &str,
    wait: Duration,
    poll: Duration,
) -> Result<Value, UiError> {
    let created = call(
        client,
        Method::POST,
        "/v1/jobs",
        Some(json!({"printer_id": printer_id, "file_id": file_id, "name": name})),
    )
    .await?;
    let mut job = job_of(&created)?.clone();
    let job_id = checked_id(str_of(&job, "job_id"), "job_")?.to_owned();
    let deadline = tokio::time::Instant::now() + wait;
    while str_of(&job, "state") == "slicing" && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(poll).await;
        job =
            job_of(&call(client, Method::GET, &format!("/v1/jobs/{job_id}"), None).await?)?.clone();
    }
    if str_of(&job, "state") != "ready" {
        // Slicing failed or is still going: the Jobs page shows it.
        return Ok(job);
    }
    let asked = call(
        client,
        Method::POST,
        &format!("/v1/jobs/{job_id}/request-print"),
        Some(json!({})),
    )
    .await?;
    tracing::info!(job_id = %job_id, "a print was asked for from the window");
    Ok(job_of(&asked)?.clone())
}

/// `Print a file`: upload the file at `source`, create the job on
/// `printer_id` and ask for approval. Never approves.
pub async fn print_file(
    client: Option<&TrayClient>,
    source: &Path,
    printer_id: &str,
    wait: Duration,
    poll: Duration,
) -> Result<Value, UiError> {
    let client = client.ok_or_else(server_down)?;
    let printer_id = checked_id(printer_id, "prn_")?;
    let name = source
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty() && n.len() <= 255)
        .ok_or_else(|| refuse("bad_request", "Refab cannot use that file's name."))?
        .to_owned();
    let kind = print_kind(&name).ok_or_else(|| {
        refuse(
            "not_printable",
            "Choose a G-code file or a model (STL, 3MF, OBJ or STEP).",
        )
    })?;
    let file = tokio::fs::File::open(source)
        .await
        .map_err(|_| refuse("cannot_read", "Refab cannot open that file."))?;
    let meta = file
        .metadata()
        .await
        .map_err(|_| refuse("cannot_read", "Refab cannot open that file."))?;
    if !meta.is_file() {
        return Err(refuse("cannot_read", "That is not a file."));
    }
    if meta.len() > MAX_PRINT_FILE {
        return Err(refuse("too_large", "That file is larger than 256 MiB."));
    }
    let path = format!("/v1/files?kind={kind}&name={}", query_value(&name));
    let response = client
        .transfer(Method::POST, &path)
        .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
        .header(reqwest::header::CONTENT_LENGTH, meta.len())
        .header(reqwest::header::ACCEPT, "application/json")
        .body(reqwest::Body::from(file))
        .send()
        .await
        .map_err(unreachable)?;
    let status = response.status().as_u16();
    let bytes = response.bytes().await.map_err(unreachable)?;
    if !(200..300).contains(&status) {
        return Err(answer_error(status, &bytes));
    }
    #[derive(Deserialize)]
    struct Stored {
        file: StoredFile,
    }
    #[derive(Deserialize)]
    struct StoredFile {
        file_id: String,
    }
    let stored: Stored = serde_json::from_slice(&bytes)
        .map_err(|_| refuse("bad_answer", "The server's answer did not parse."))?;
    let file_id = checked_id(&stored.file.file_id, "fil_")?.to_owned();
    let stem = name.rsplit_once('.').map_or(name.as_str(), |(s, _)| s);
    create_and_request(client, printer_id, &file_id, stem, wait, poll).await
}

/// `Print again` on a finished job: a new job with the same file, printer
/// and name, then ask for approval. Never approves.
pub async fn print_again(
    client: Option<&TrayClient>,
    job_id: &str,
    wait: Duration,
    poll: Duration,
) -> Result<Value, UiError> {
    let client = client.ok_or_else(server_down)?;
    let job_id = checked_id(job_id, "job_")?;
    let answer = call(client, Method::GET, &format!("/v1/jobs/{job_id}"), None).await?;
    let old = job_of(&answer)?;
    if !FINAL.contains(&str_of(old, "state")) {
        return Err(refuse(
            "job_not_finished",
            "This print has not finished. Print it again once it has.",
        ));
    }
    let printer_id = checked_id(str_of(old, "printer_id"), "prn_")?.to_owned();
    let file_id = checked_id(str_of(old, "file_id"), "fil_")?.to_owned();
    let name = str_of(old, "name").to_owned();
    create_and_request(client, &printer_id, &file_id, &name, wait, poll).await
}

/// A `.partial` file next to `dest`, renamed into place when complete.
fn partial(dest: &Path) -> std::path::PathBuf {
    let mut name = dest
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(".partial");
    dest.with_file_name(name)
}

/// `Back up now`: `POST /v1/backup`, streamed to `dest`. Nothing is left at
/// `dest` on a failure. Returns the archive's size.
pub async fn back_up(client: Option<&TrayClient>, dest: &Path) -> Result<u64, UiError> {
    use futures_util::StreamExt;
    let client = client.ok_or_else(server_down)?;
    let response = client
        .transfer(Method::POST, "/v1/backup")
        .header(reqwest::header::ACCEPT, "application/zip")
        .send()
        .await
        .map_err(unreachable)?;
    let status = response.status().as_u16();
    if status != 200 {
        let bytes = response.bytes().await.map_err(unreachable)?;
        return Err(answer_error(status, &bytes));
    }
    let tmp = partial(dest);
    let cannot_write = |_| refuse("cannot_write", "Refab cannot save the back-up there.");
    let mut out = tokio::fs::File::create(&tmp).await.map_err(cannot_write)?;
    let mut stream = response.bytes_stream();
    let mut total = 0u64;
    let written: Result<(), UiError> = async {
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(unreachable)?;
            total += chunk.len() as u64;
            out.write_all(&chunk).await.map_err(cannot_write)?;
        }
        out.flush().await.map_err(cannot_write)?;
        out.sync_all().await.map_err(cannot_write)
    }
    .await;
    drop(out);
    if let Err(e) = written {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(e);
    }
    tokio::fs::rename(&tmp, dest)
        .await
        .map_err(|_| refuse("cannot_write", "Refab cannot save the back-up there."))?;
    tracing::info!(bytes = total, "a back-up was saved");
    Ok(total)
}

/// `Restore…`: the chosen archive as the body of `POST /v1/restore`. On
/// `202` the answer's `restore` (what was staged); the caller then asks the
/// supervisor to apply it.
pub async fn restore_backup(client: Option<&TrayClient>, source: &Path) -> Result<Value, UiError> {
    let client = client.ok_or_else(server_down)?;
    let file = tokio::fs::File::open(source)
        .await
        .map_err(|_| refuse("cannot_read", "Refab cannot open that file."))?;
    let meta = file
        .metadata()
        .await
        .map_err(|_| refuse("cannot_read", "Refab cannot open that file."))?;
    if !meta.is_file() {
        return Err(refuse("cannot_read", "That is not a file."));
    }
    let response = client
        .transfer(Method::POST, "/v1/restore")
        .header(reqwest::header::CONTENT_TYPE, "application/zip")
        .header(reqwest::header::CONTENT_LENGTH, meta.len())
        .header(reqwest::header::ACCEPT, "application/json")
        .body(reqwest::Body::from(file))
        .send()
        .await
        .map_err(unreachable)?;
    let status = response.status().as_u16();
    let bytes = response.bytes().await.map_err(unreachable)?;
    if status != 202 {
        return Err(answer_error(status, &bytes));
    }
    let answer: Value = serde_json::from_slice(&bytes)
        .map_err(|_| refuse("bad_answer", "The server's answer did not parse."))?;
    answer
        .get("restore")
        .cloned()
        .ok_or_else(|| refuse("bad_answer", "The server's answer did not parse."))
}

/// The Activity page's filters, as the window sends them.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActivityFilter {
    pub actor: Option<String>,
    pub printer_id: Option<String>,
    pub since: Option<String>,
    pub until: Option<String>,
}

/// The most entries one CSV export holds.
pub const MAX_EXPORT: usize = 100_000;

fn csv_cell(s: &str) -> String {
    // A leading formula character is neutralised for spreadsheets.
    let s = if s.starts_with(['=', '+', '-', '@']) {
        format!("'{s}")
    } else {
        s.to_owned()
    };
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s
    }
}

/// `Export CSV…`: every entry matching `filter`, newest first, written to
/// `dest` (through a `.partial` file). Returns how many were written.
pub async fn export_activity(
    client: Option<&TrayClient>,
    filter: &ActivityFilter,
    dest: &Path,
) -> Result<usize, UiError> {
    let client = client.ok_or_else(server_down)?;
    let mut base = String::from("/v1/activity?limit=500");
    for (key, value) in [
        ("actor", &filter.actor),
        ("printer_id", &filter.printer_id),
        ("since", &filter.since),
        ("until", &filter.until),
    ] {
        if let Some(v) = value.as_deref().filter(|v| !v.is_empty()) {
            base.push_str(&format!("&{key}={}", query_value(v)));
        }
    }
    let mut csv = String::from("time,who_kind,who,action,printer,subject,result,detail\n");
    let mut count = 0usize;
    let mut before: Option<String> = None;
    loop {
        let path = match &before {
            Some(b) => format!("{base}&before={}", query_value(b)),
            None => base.clone(),
        };
        let page = call(client, Method::GET, &path, None).await?;
        let entries = page
            .get("activity")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for e in &entries {
            let detail = e.get("detail").map(Value::to_string).unwrap_or_default();
            let cells = [
                str_of(e, "at").to_owned(),
                str_of(e, "actor_kind").to_owned(),
                str_of(e, "actor_id").to_owned(),
                str_of(e, "action").to_owned(),
                str_of(e, "printer_id").to_owned(),
                str_of(e, "subject").to_owned(),
                str_of(e, "result").to_owned(),
                detail,
            ];
            let row: Vec<String> = cells.iter().map(|c| csv_cell(c)).collect();
            csv.push_str(&row.join(","));
            csv.push('\n');
            count += 1;
        }
        before = page
            .get("next_before")
            .and_then(Value::as_str)
            .map(str::to_owned);
        if before.is_none() || entries.is_empty() || count >= MAX_EXPORT {
            break;
        }
    }
    let tmp = partial(dest);
    let cannot_write = |_| refuse("cannot_write", "Refab cannot save the file there.");
    tokio::fs::write(&tmp, csv.as_bytes())
        .await
        .map_err(cannot_write)?;
    tokio::fs::rename(&tmp, dest).await.map_err(cannot_write)?;
    Ok(count)
}

/// The origin of an address as the server binds a key to it: scheme, host
/// (lower-case) and port, the default made explicit.
pub fn origin_of(url: &str) -> Option<String> {
    let url = reqwest::Url::parse(url.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url
        .host_str()
        .filter(|h| !h.is_empty())?
        .to_ascii_lowercase();
    let port = url.port_or_known_default()?;
    Some(format!("{}://{host}:{port}", url.scheme()))
}

/// Save the OpenAI-compatible key for the saved address's origin
/// (`app-socket.md`, "The model API keys"). The value never leaves Rust but
/// to the server.
pub async fn set_openai_compatible_api_key(
    client: Option<&TrayClient>,
    value: Secret,
) -> Result<(), UiError> {
    let client = client.ok_or_else(server_down)?;
    if value.expose().trim().is_empty() {
        return Err(refuse("bad_request", "The key is empty."));
    }
    let assistant = call(client, Method::GET, "/v1/assistant", None).await?;
    let base_url = assistant
        .pointer("/settings/base_url")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let origin = origin_of(base_url)
        .ok_or_else(|| refuse("no_base_url", "Save the address first, then enter its key."))?;
    let body = zeroize::Zeroizing::new(
        json!({"value": value.expose(), "origin": origin})
            .to_string()
            .into_bytes(),
    );
    let (status, bytes) = client
        .raw(
            Method::PUT,
            "/v1/secrets/openai-compatible-api-key",
            Some(body.to_vec()),
        )
        .await
        .map_err(|_| refuse("server_down", "The Refab server on this PC did not answer."))?;
    if !(200..300).contains(&status) {
        return Err(answer_error(status, &bytes));
    }
    tracing::info!("the OpenAI-compatible key was saved from the window");
    Ok(())
}

/// The keys Settings › Assistant may remove.
pub const MODEL_KEYS: &[&str] = &["model-api-key", "openai-compatible-api-key"];

/// `Remove` a model API key (`DELETE /v1/secrets/{name}`).
pub async fn remove_model_api_key(client: Option<&TrayClient>, name: &str) -> Result<(), UiError> {
    let client = client.ok_or_else(server_down)?;
    if !MODEL_KEYS.contains(&name) {
        return Err(refuse("bad_request", "That is not a model key."));
    }
    let (status, bytes) = client
        .raw(Method::DELETE, &format!("/v1/secrets/{name}"), None)
        .await
        .map_err(|_| refuse("server_down", "The Refab server on this PC did not answer."))?;
    if !(200..300).contains(&status) && status != 404 {
        return Err(answer_error(status, &bytes));
    }
    Ok(())
}

/// This install, as Settings and the agents' set-up text show it
/// (`desktop-app.md`, "Set-up for agents on the PC", "Settings"): known to
/// the tray, never from an agent. No token, no secret.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct InstallInfo {
    /// The full path of `refab-api.exe`, as Windows reports it.
    pub exe: String,
    /// The loopback listener's port.
    pub port: u16,
    /// The data folder.
    pub data_dir: String,
    /// The app's version.
    pub version: String,
}

/// This install's values.
pub fn install_info(host: &crate::host::Host) -> InstallInfo {
    let config = &host.inner.config;
    InstallInfo {
        exe: config.server_program.to_string_lossy().into_owned(),
        port: config.listen_addr.port(),
        data_dir: config.data_dir.to_string_lossy().into_owned(),
        version: env!("CARGO_PKG_VERSION").into(),
    }
}

/// The licence list the installer puts at the top of the install folder
/// (`releases.md`, step 5; ADR-0043), shown in Settings › About.
pub const NOTICES_FILE: &str = "THIRD-PARTY-NOTICES.txt";
/// The most `third_party_notices` reads: the file is a few MiB.
pub const NOTICES_MAX: u64 = 32 * 1024 * 1024;

/// `third_party_notices`' answer.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Notices {
    pub text: String,
}

/// The text of [`NOTICES_FILE`] in `resource_dir` (Tauri's resource folder:
/// the install folder), and no other file. `not_found` without it (a
/// development build); `too_large` over [`NOTICES_MAX`].
pub fn third_party_notices(resource_dir: Option<&Path>) -> Result<Notices, UiError> {
    use std::io::Read as _;
    let missing = || {
        refuse(
            "not_found",
            "The licence list is not in this build. Each release has it as THIRD-PARTY-NOTICES.txt.",
        )
    };
    let path = resource_dir.ok_or_else(missing)?.join(NOTICES_FILE);
    let file = std::fs::File::open(&path).map_err(|_| missing())?;
    let meta = file.metadata().map_err(|_| missing())?;
    if !meta.is_file() {
        return Err(missing());
    }
    let too_large = || refuse("too_large", "The licence list is larger than Refab shows.");
    if meta.len() > NOTICES_MAX {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    file.take(NOTICES_MAX + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| missing())?;
    if bytes.len() as u64 > NOTICES_MAX {
        return Err(too_large());
    }
    Ok(Notices {
        text: String::from_utf8_lossy(&bytes).into_owned(),
    })
}

fn refuse_while_active(host: &crate::host::Host, what: &str) -> Result<(), UiError> {
    let snapshot = host.core().snapshot_now();
    if snapshot.printers.iter().any(super::lifecycle::is_active) {
        return Err(refuse(
            "printer_active",
            format!("A printer is busy. {what} once every printer is idle."),
        ));
    }
    Ok(())
}

/// `Restart server` (Settings › Diagnostics): refused while a printer is
/// active; the supervisor also waits until none is.
pub async fn restart_server(host: &crate::host::Host) -> Result<(), UiError> {
    refuse_while_active(host, "Restart the server")?;
    host.supervisor()
        .request(crate::supervisor::Change::Restart)
        .await;
    tracing::info!("a server restart was asked for from the window");
    Ok(())
}

/// After the server staged a restore: check again, here, that every printer
/// is idle (the bridge's own view), then restart the server with the
/// staged data moved into place.
pub async fn apply_restore(host: &crate::host::Host) -> Result<(), UiError> {
    refuse_while_active(host, "Restore")?;
    host.supervisor()
        .request(crate::supervisor::Change::ApplyRestore)
        .await;
    tracing::info!("a staged restore will be applied at the server's restart");
    Ok(())
}

/// `Save support bundle…` to `dest`.
pub async fn save_support_bundle(host: &crate::host::Host, dest: &Path) -> Result<(), UiError> {
    let server = serde_json::to_value(host.server_status())
        .ok()
        .and_then(|v| v.get("state").and_then(Value::as_str).map(str::to_owned))
        .unwrap_or_else(|| "unknown".into());
    let bridge = serde_json::to_value(host.bridge_status())
        .map(|v| v.to_string())
        .unwrap_or_default();
    let facts = crate::data::BundleFacts {
        app_version: env!("CARGO_PKG_VERSION").into(),
        server,
        bridge: crate::logging::redact(&bridge),
    };
    let logs = host.inner.config.logs_dir.clone();
    let dest = dest.to_path_buf();
    tokio::task::spawn_blocking(move || crate::data::write_support_bundle(&logs, &facts, &dest))
        .await
        .map_err(|_| refuse("cannot_write", "Refab cannot save the bundle there."))?
        .map_err(|_| refuse("cannot_write", "Refab cannot save the bundle there."))
}

#[cfg(test)]
mod tests;
