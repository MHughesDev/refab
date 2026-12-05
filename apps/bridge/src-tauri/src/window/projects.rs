//! The Projects page's files (`desktop-app.md`, "As built (P1-16):
//! Projects"; `projects.md`). The `api` gateway carries JSON text only, so a
//! project's files, its `.refab` export and an import travel here, in Rust,
//! with the tray credential, which never reaches the web view:
//!
//! - [`file_content`]: a file's bytes for the 3D view and the photos (a
//!   read), at most [`MAX_FILE_BYTES`];
//! - [`export_to`]: `GET /v1/projects/{project_id}/export`, streamed to the
//!   file the person chose in the save dialog;
//! - [`import_from`]: the file the person chose in the open dialog, streamed
//!   as the body of `POST /v1/projects/import`. Nothing in the archive is
//!   checked here: the server checks it and its refusal comes back as it is;
//! - [`file_on_disk`]: where a project file is, for `Show in folder`, from
//!   the manifest's path (the web view never names a path).
//!
//! The dialogs and Explorer are the shell's (Windows); everything here is
//! tested on every platform. Bodies and answers are never logged.

use std::path::{Path, PathBuf};

use reqwest::Method;
use serde::Deserialize;
use tokio::io::AsyncWriteExt;

use super::gateway::WindowAnswer;
use crate::commands::UiError;
use crate::http::TrayClient;

/// The largest file the window reads (`project_file`).
pub const MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;

/// The largest archive the server takes (`projects.md`, "Export and
/// import"); a larger file is still sent and refused by the server, which
/// is the one that checks: this only bounds an export written here.
pub const MAX_ARCHIVE_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// The project folder's role folders (`projects.md`, "The project folder").
const ROLE_FOLDERS: &[&str] = &[
    "photos", "scans", "cad", "models", "gcode", "renders", "files",
];

pub(crate) fn refuse(code: &str, message: impl Into<String>) -> UiError {
    UiError {
        code: code.into(),
        message: message.into(),
    }
}

pub(crate) fn server_down() -> UiError {
    refuse(
        "server_down",
        "The Refab server on this PC is not running right now. Try again when it is back.",
    )
}

/// An ID of the given kind: `<prefix>` then letters, digits, `_` and `-`,
/// at most 80 characters in all.
pub(crate) fn checked_id<'a>(id: &'a str, prefix: &str) -> Result<&'a str, UiError> {
    let ok = id.len() <= 80
        && id.len() > prefix.len()
        && id.starts_with(prefix)
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
    if ok {
        Ok(id)
    } else {
        Err(refuse("bad_request", "That is not a valid ID."))
    }
}

/// The server's error body as the window's error.
pub(crate) fn answer_error(status: u16, body: &[u8]) -> UiError {
    #[derive(Deserialize)]
    struct Body {
        error: Fields,
    }
    #[derive(Deserialize)]
    struct Fields {
        code: String,
        #[serde(default)]
        message: String,
    }
    match serde_json::from_slice::<Body>(body) {
        Ok(b) => UiError {
            message: if b.error.message.is_empty() {
                format!("The server refused it ({}).", b.error.code)
            } else {
                b.error.message
            },
            code: b.error.code,
        },
        Err(_) => refuse(
            &format!("http_{status}"),
            "That did not go through. Try again.",
        ),
    }
}

pub(crate) fn unreachable(_: reqwest::Error) -> UiError {
    refuse("server_down", "The Refab server on this PC did not answer.")
}

/// A file's bytes (`GET /v1/files/{file_id}/content`), for the 3D view and
/// the photos. Refused over [`MAX_FILE_BYTES`] (`too_large`).
pub async fn file_content(client: Option<&TrayClient>, file_id: &str) -> Result<Vec<u8>, UiError> {
    let file_id = checked_id(file_id, "fil_")?;
    let client = client.ok_or_else(server_down)?;
    let mut response = client
        .transfer(Method::GET, &format!("/v1/files/{file_id}/content"))
        .send()
        .await
        .map_err(unreachable)?;
    let status = response.status().as_u16();
    if !response.status().is_success() {
        let body = response.bytes().await.map_err(unreachable)?;
        return Err(answer_error(status, &body));
    }
    let too_large = || refuse("too_large", "This file is too large to show here.");
    if response
        .content_length()
        .is_some_and(|n| n > MAX_FILE_BYTES)
    {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(unreachable)? {
        if (bytes.len() + chunk.len()) as u64 > MAX_FILE_BYTES {
            return Err(too_large());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

/// The file name the save dialog suggests: the project's name with only
/// letters, digits, spaces, `-` and `_` (anything else becomes `_`), at
/// most 64 characters, and `.refab`. The person can change it.
pub fn export_file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| !c.is_control())
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .take(64)
        .collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        "project.refab".into()
    } else {
        format!("{cleaned}.refab")
    }
}

/// The temporary file an export is written to, beside `dest`.
pub fn partial_path(dest: &Path) -> PathBuf {
    let mut name = dest.file_name().unwrap_or_default().to_os_string();
    name.push(".part");
    dest.with_file_name(name)
}

/// What an export wrote.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Exported {
    /// The bytes written.
    pub bytes: u64,
    /// The file's name (not its folder), for the page's one line.
    pub file_name: String,
}

/// Export a project to `dest` (the file the person chose): the archive is
/// streamed to `<dest>.part` and renamed over `dest` once complete. On any
/// failure the partial file is removed and `dest` is left as it was.
pub async fn export_to(
    client: Option<&TrayClient>,
    project_id: &str,
    dest: &Path,
) -> Result<Exported, UiError> {
    let project_id = checked_id(project_id, "prj_")?;
    let client = client.ok_or_else(server_down)?;
    let mut response = client
        .transfer(Method::GET, &format!("/v1/projects/{project_id}/export"))
        .send()
        .await
        .map_err(unreachable)?;
    let status = response.status().as_u16();
    if !response.status().is_success() {
        let body = response.bytes().await.map_err(unreachable)?;
        return Err(answer_error(status, &body));
    }
    let part = partial_path(dest);
    let written = async {
        let mut file = tokio::fs::File::create(&part).await.map_err(|_| {
            refuse(
                "cannot_write",
                "Refab cannot write a file there. Choose another folder.",
            )
        })?;
        let mut bytes = 0u64;
        while let Some(chunk) = response.chunk().await.map_err(unreachable)? {
            bytes += chunk.len() as u64;
            if bytes > MAX_ARCHIVE_BYTES {
                return Err(refuse(
                    "export_too_large",
                    "This project is too large to export (over 4 GiB).",
                ));
            }
            file.write_all(&chunk).await.map_err(|_| {
                refuse(
                    "cannot_write",
                    "Refab could not finish writing the file. Is the disk full?",
                )
            })?;
        }
        file.flush().await.map_err(|_| {
            refuse(
                "cannot_write",
                "Refab could not finish writing the file. Is the disk full?",
            )
        })?;
        file.sync_all().await.ok();
        drop(file);
        Ok(bytes)
    }
    .await;
    let bytes = match written {
        Ok(b) => b,
        Err(e) => {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(e);
        }
    };
    if tokio::fs::rename(&part, dest).await.is_err() {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(refuse(
            "cannot_write",
            "Refab could not save the file there. Is it open in another program?",
        ));
    }
    tracing::info!(bytes, "a project was exported");
    Ok(Exported {
        bytes,
        file_name: dest
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
    })
}

/// Import the `.refab` file at `source` (the file the person chose): its
/// bytes go, as they are, as the body of `POST /v1/projects/import`. The
/// server checks the archive; its answer (`201 {project}`, or a refusal such
/// as `422 bad_project`) comes back as the gateway's answers do.
pub async fn import_from(
    client: Option<&TrayClient>,
    source: &Path,
) -> Result<WindowAnswer, UiError> {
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
        .transfer(Method::POST, "/v1/projects/import")
        .header(reqwest::header::CONTENT_TYPE, "application/zip")
        .header(reqwest::header::CONTENT_LENGTH, meta.len())
        .header(reqwest::header::ACCEPT, "application/json")
        .body(reqwest::Body::from(file))
        .send()
        .await
        .map_err(unreachable)?;
    let status = response.status().as_u16();
    let bytes = response.bytes().await.map_err(unreachable)?;
    if client.holds_credential(&bytes) {
        tracing::error!("an import answer held the tray credential: withheld");
        return Err(refuse("bad_answer", "The server's answer was withheld."));
    }
    let body = String::from_utf8(bytes.to_vec())
        .map_err(|_| refuse("bad_answer", "The server's answer did not parse."))?;
    tracing::info!(status, "a project import was sent");
    Ok(WindowAnswer { status, body })
}

/// A manifest path as `projects.md` allows it: a role folder, then segments
/// of letters, digits, `.`, `_` and `-` (none starting with `.`), each at
/// most 100 characters, at most 300 in all, `/` between them.
pub fn manifest_path_ok(path: &str) -> bool {
    if path.is_empty() || path.len() > 300 {
        return false;
    }
    let mut segments = path.split('/');
    let Some(first) = segments.next() else {
        return false;
    };
    if !ROLE_FOLDERS.contains(&first) {
        return false;
    }
    let mut rest = 0;
    for s in segments {
        rest += 1;
        let ok = (1..=100).contains(&s.len())
            && !s.starts_with('.')
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
        if !ok {
            return false;
        }
    }
    rest > 0
}

/// Where a project's file is on this PC, for `Show in folder`: the path
/// comes from the server's manifest (`GET /v1/projects/{project_id}/files`),
/// is checked against the manifest's rule and joined under
/// `<data folder>/files/projects/<project_id>/`. The web view sends only the
/// two IDs.
pub async fn file_on_disk(
    client: Option<&TrayClient>,
    data_dir: &Path,
    project_id: &str,
    file_id: &str,
) -> Result<PathBuf, UiError> {
    #[derive(Deserialize)]
    struct Files {
        files: Vec<Entry>,
    }
    #[derive(Deserialize)]
    struct Entry {
        file_id: String,
        path: String,
    }
    let project_id = checked_id(project_id, "prj_")?;
    let file_id = checked_id(file_id, "fil_")?;
    let client = client.ok_or_else(server_down)?;
    let response = client
        .transfer(Method::GET, &format!("/v1/projects/{project_id}/files"))
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(unreachable)?;
    let status = response.status().as_u16();
    let body = response.bytes().await.map_err(unreachable)?;
    if !(200..300).contains(&status) {
        return Err(answer_error(status, &body));
    }
    let files: Files = serde_json::from_slice(&body)
        .map_err(|_| refuse("bad_answer", "The server's answer did not parse."))?;
    let entry = files
        .files
        .into_iter()
        .find(|f| f.file_id == file_id)
        .ok_or_else(|| refuse("not_found", "That file is no longer in this project."))?;
    if !manifest_path_ok(&entry.path) {
        tracing::warn!("a project file's path broke the manifest rule: not opened");
        return Err(refuse("bad_path", "Refab cannot show this file."));
    }
    let mut path = data_dir.join("files").join("projects").join(project_id);
    for segment in entry.path.split('/') {
        path.push(segment);
    }
    if !path.is_file() {
        return Err(refuse("not_found", "The file is not on this PC any more."));
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::channel::Ready;
    use refab_bridge_core::protocol::{Secret, TokenKeySet};
    use std::net::SocketAddr;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    const CREDENTIAL: &str = "rft.0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const PROJECT: &str = "prj_01JEZ3Q6V8C0000000000000P1";
    const FILE: &str = "fil_01JEZ3Q6V8C0000000000000F1";

    /// One request the stand-in server got: its line, its headers (lower
    /// case) and its body.
    #[derive(Clone, Debug)]
    struct Seen {
        line: String,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    }

    type Reply = (u16, &'static str, Vec<u8>);

    /// A stand-in server: `reply` answers each request.
    async fn server(
        reply: impl Fn(&Seen) -> Reply + Send + Sync + 'static,
    ) -> (SocketAddr, Arc<Mutex<Vec<Seen>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let record = seen.clone();
        let reply = Arc::new(reply);
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let record = record.clone();
                let reply = reply.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut byte = [0u8; 1];
                    while !buf.ends_with(b"\r\n\r\n") {
                        if socket.read(&mut byte).await.unwrap_or(0) == 0 {
                            return;
                        }
                        buf.push(byte[0]);
                    }
                    let head = String::from_utf8_lossy(&buf).into_owned();
                    let mut lines = head.split("\r\n");
                    let line = lines.next().unwrap_or_default().to_owned();
                    let headers: Vec<(String, String)> = lines
                        .filter_map(|l| l.split_once(':'))
                        .map(|(n, v)| (n.trim().to_ascii_lowercase(), v.trim().to_owned()))
                        .collect();
                    let length = headers
                        .iter()
                        .find(|(n, _)| n == "content-length")
                        .and_then(|(_, v)| v.parse().ok())
                        .unwrap_or(0usize);
                    let mut body = vec![0u8; length];
                    let _ = socket.read_exact(&mut body).await;
                    let s = Seen {
                        line,
                        headers,
                        body,
                    };
                    let (status, kind, answer) = reply(&s);
                    record.lock().unwrap().push(s);
                    let head = format!(
                        "HTTP/1.1 {status} X\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        answer.len()
                    );
                    let _ = socket.write_all(head.as_bytes()).await;
                    let _ = socket.write_all(&answer).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        (addr, seen)
    }

    fn client(addr: SocketAddr) -> TrayClient {
        TrayClient::new(&Ready {
            loopback: addr,
            lan: None,
            cert_fingerprint: "0".repeat(64),
            tray_credential: Secret::new(CREDENTIAL.to_owned()),
            token_keys: TokenKeySet { keys: vec![] },
        })
    }

    fn header<'a>(s: &'a Seen, name: &str) -> Option<&'a str> {
        s.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    #[tokio::test]
    async fn import_refuses_bad_files_via_server() {
        // The window checks nothing in the archive: the file goes to the
        // server as it is, with the credential, and the server's refusal
        // comes back to the page unchanged.
        let (addr, seen) = server(|_| {
            (
                422,
                "application/json",
                br#"{"error":{"code":"bad_project","message":"The archive's first entry is not project.json."}}"#.to_vec(),
            )
        })
        .await;
        let dir = tempfile::tempdir().unwrap();
        let bad = dir.path().join("not-a-project.refab");
        std::fs::write(&bad, b"PK\x03\x04 this is not a project").unwrap();
        let answer = import_from(Some(&client(addr)), &bad).await.unwrap();
        assert_eq!(answer.status, 422);
        assert!(answer.body.contains("bad_project"));
        assert!(answer.body.contains("not project.json"));
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].line, "POST /v1/projects/import HTTP/1.1");
        assert_eq!(header(&seen[0], "content-type"), Some("application/zip"));
        assert_eq!(
            header(&seen[0], "authorization"),
            Some(format!("Bearer {CREDENTIAL}").as_str())
        );
        assert_eq!(seen[0].body, b"PK\x03\x04 this is not a project");

        // A file that cannot be read is not sent at all.
        let none = import_from(Some(&client(addr)), &dir.path().join("missing.refab"))
            .await
            .unwrap_err();
        assert_eq!(none.code, "cannot_read");
        let folder = import_from(Some(&client(addr)), dir.path()).await;
        assert!(folder.is_err());
        // Nor with the server down.
        assert_eq!(
            import_from(None, &bad).await.unwrap_err().code,
            "server_down"
        );
    }

    #[tokio::test]
    async fn an_import_the_server_takes_comes_back_as_its_answer() {
        let (addr, _) = server(|_| {
            (
                201,
                "application/json",
                br#"{"project":{"project_id":"prj_1","name":"Knob"}}"#.to_vec(),
            )
        })
        .await;
        let dir = tempfile::tempdir().unwrap();
        let good = dir.path().join("knob.refab");
        std::fs::write(&good, b"PK").unwrap();
        let answer = import_from(Some(&client(addr)), &good).await.unwrap();
        assert_eq!(answer.status, 201);
        assert!(answer.body.contains("Knob"));
        // An answer that holds the credential is withheld.
        let (addr, _) = server(|_| {
            (
                201,
                "application/json",
                format!("{{\"x\":\"{CREDENTIAL}\"}}").into_bytes(),
            )
        })
        .await;
        let e = import_from(Some(&client(addr)), &good).await.unwrap_err();
        assert_eq!(e.code, "bad_answer");
    }

    #[tokio::test]
    async fn export_streams_to_the_chosen_file_and_leaves_none_on_failure() {
        let archive: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let body = archive.clone();
        let (addr, seen) = server(move |s| {
            if s.line.starts_with(&format!("GET /v1/projects/{PROJECT}/export ")) {
                (200, "application/zip", body.clone())
            } else {
                (409, "application/json", br#"{"error":{"code":"project_needs_attention","message":"Rebuild the project list first."}}"#.to_vec())
            }
        })
        .await;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("Knob.refab");
        let done = export_to(Some(&client(addr)), PROJECT, &dest)
            .await
            .unwrap();
        assert_eq!(done.bytes, archive.len() as u64);
        assert_eq!(done.file_name, "Knob.refab");
        assert_eq!(std::fs::read(&dest).unwrap(), archive);
        assert!(!partial_path(&dest).exists());
        assert_eq!(
            header(&seen.lock().unwrap()[0], "authorization"),
            Some(format!("Bearer {CREDENTIAL}").as_str())
        );

        // A refusal: the server's words, and no file.
        let other = dir.path().join("Other.refab");
        let e = export_to(
            Some(&client(addr)),
            "prj_01JEZ3Q6V8C0000000000000P2",
            &other,
        )
        .await
        .unwrap_err();
        assert_eq!(e.code, "project_needs_attention");
        assert_eq!(e.message, "Rebuild the project list first.");
        assert!(!other.exists() && !partial_path(&other).exists());

        // An ID that is not a project's is refused before anything is sent.
        let before = seen.lock().unwrap().len();
        for bad in ["../x", "prj_a/b", "fil_01JEZ", "prj_", ""] {
            assert_eq!(
                export_to(Some(&client(addr)), bad, &other)
                    .await
                    .unwrap_err()
                    .code,
                "bad_request",
                "{bad}"
            );
        }
        assert_eq!(seen.lock().unwrap().len(), before);
    }

    #[tokio::test]
    async fn file_content_is_bounded_and_checked() {
        let (addr, seen) = server(|s| {
            if s.line.contains(FILE) {
                (200, "model/stl", b"solid knob".to_vec())
            } else {
                (
                    404,
                    "application/json",
                    br#"{"error":{"code":"not_found","message":"No such file."}}"#.to_vec(),
                )
            }
        })
        .await;
        let c = client(addr);
        assert_eq!(file_content(Some(&c), FILE).await.unwrap(), b"solid knob");
        let missing = file_content(Some(&c), "fil_01JEZ3Q6V8C0000000000000F9")
            .await
            .unwrap_err();
        assert_eq!(missing.code, "not_found");
        for bad in ["prj_01JEZ3Q6V8C0000000000000P1", "fil_../../x", "fil_a%2Fb"] {
            assert_eq!(
                file_content(Some(&c), bad).await.unwrap_err().code,
                "bad_request"
            );
        }
        assert_eq!(seen.lock().unwrap().len(), 2);
        assert_eq!(
            seen.lock().unwrap()[0].line,
            format!("GET /v1/files/{FILE}/content HTTP/1.1")
        );
    }

    #[tokio::test]
    async fn show_in_folder_uses_the_manifest_path_only() {
        let (addr, _) = server(|_| {
            (
                200,
                "application/json",
                serde_json::json!({"files": [
                    {"file_id": FILE, "path": "models/dsn_01JEZ3Q6V8C0000000000000D1/v1/part.stl"},
                    {"file_id": "fil_01JEZ3Q6V8C0000000000000F2", "path": "models/../../../Windows/notepad.exe"},
                    {"file_id": "fil_01JEZ3Q6V8C0000000000000F3", "path": "C:/Windows/notepad.exe"},
                ]})
                .to_string()
                .into_bytes(),
            )
        })
        .await;
        let c = client(addr);
        let data = tempfile::tempdir().unwrap();
        let folder = data
            .path()
            .join("files/projects")
            .join(PROJECT)
            .join("models/dsn_01JEZ3Q6V8C0000000000000D1/v1");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("part.stl"), b"solid").unwrap();
        let path = file_on_disk(Some(&c), data.path(), PROJECT, FILE)
            .await
            .unwrap();
        assert_eq!(path, folder.join("part.stl"));
        for bad in [
            "fil_01JEZ3Q6V8C0000000000000F2",
            "fil_01JEZ3Q6V8C0000000000000F3",
        ] {
            assert_eq!(
                file_on_disk(Some(&c), data.path(), PROJECT, bad)
                    .await
                    .unwrap_err()
                    .code,
                "bad_path"
            );
        }
        assert_eq!(
            file_on_disk(
                Some(&c),
                data.path(),
                PROJECT,
                "fil_01JEZ3Q6V8C0000000000000F4"
            )
            .await
            .unwrap_err()
            .code,
            "not_found"
        );
    }

    #[test]
    fn manifest_paths_follow_the_rule() {
        for ok in [
            "photos/dsn_1/0001.jpg",
            "models/part.stl",
            "files/a-b_c.txt",
            "cad/dsn_1/v1/design.json",
        ] {
            assert!(manifest_path_ok(ok), "{ok}");
        }
        for bad in [
            "",
            "models",
            "models/",
            "/models/a",
            "models/../x",
            "models/.hidden",
            "models\\a",
            "C:/a",
            "other/a",
            "models/a b",
            "models//a",
            "models/a:b",
        ] {
            assert!(!manifest_path_ok(bad), "{bad}");
        }
        assert!(!manifest_path_ok(&format!("models/{}", "a".repeat(101))));
    }

    #[test]
    fn export_names_are_plain() {
        assert_eq!(export_file_name("Amplifier knob"), "Amplifier knob.refab");
        assert_eq!(export_file_name("a/b\\c:d"), "a_b_c_d.refab");
        assert_eq!(export_file_name("  "), "project.refab");
        assert_eq!(export_file_name("..").len(), "__.refab".len());
        assert_eq!(
            partial_path(Path::new("x/K.refab")),
            Path::new("x/K.refab.part")
        );
    }
}
