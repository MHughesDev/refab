//! Settings › Slicer's `Choose…` (G-01; `desktop-app.md`; `jobs-api.md`,
//! "Slicer"). The web view never names a program: the shell opens Windows'
//! open dialog, and the path the person picked goes to `PUT /v1/slicer`
//! from here, with the tray credential, which never reaches the web view.
//! The server runs the program's own `--help` and keeps it only if it is
//! OrcaSlicer or PrusaSlicer; its answer (or refusal) goes back as it is.
//!
//! The dialog is the shell's (Windows); everything here is tested on every
//! platform. Paths and answers are never logged.

use std::path::Path;

use reqwest::Method;

use super::gateway::WindowAnswer;
use super::projects::{refuse, server_down};
use crate::commands::UiError;
use crate::http::TrayClient;

/// The open dialog's filter: programs.
pub const PROGRAMS: (&str, &[&str]) = ("Programs", &["exe"]);

/// `PUT /v1/slicer` `{path}` for the program the person picked.
pub async fn choose(client: Option<&TrayClient>, program: &Path) -> Result<WindowAnswer, UiError> {
    let client = client.ok_or_else(server_down)?;
    let Some(path) = program.to_str() else {
        return Err(refuse(
            "bad_request",
            "Refab cannot use a program with that name.",
        ));
    };
    let body = serde_json::to_vec(&serde_json::json!({ "path": path }))
        .map_err(|_| refuse("bad_request", "Refab cannot use a program with that name."))?;
    let (status, bytes) = client
        .raw(Method::PUT, "/v1/slicer", Some(body))
        .await
        .map_err(|_| refuse("server_down", "The Refab server on this PC did not answer."))?;
    if client.holds_credential(&bytes) {
        tracing::error!("a slicer answer held the tray credential: withheld");
        return Err(refuse("bad_answer", "The server's answer was withheld."));
    }
    let body = String::from_utf8(bytes)
        .map_err(|_| refuse("bad_answer", "The server's answer did not parse."))?;
    Ok(WindowAnswer { status, body })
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

    /// A stand-in server that answers every request with `answer` and
    /// records each request's head and body.
    async fn server(
        status: u16,
        answer: String,
    ) -> (SocketAddr, Arc<Mutex<Vec<(String, Vec<u8>)>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let record = seen.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    if socket.read(&mut byte).await.unwrap_or(0) == 0 {
                        break;
                    }
                    head.push(byte[0]);
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                let length = head
                    .lines()
                    .filter_map(|l| l.split_once(':'))
                    .find(|(n, _)| n.trim().eq_ignore_ascii_case("content-length"))
                    .and_then(|(_, v)| v.trim().parse().ok())
                    .unwrap_or(0usize);
                let mut body = vec![0u8; length];
                let _ = socket.read_exact(&mut body).await;
                record.lock().unwrap().push((head, body));
                let reply = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                    answer.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
                let _ = socket.shutdown().await;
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

    #[tokio::test]
    async fn the_picked_program_goes_to_the_server_with_the_tray_credential() {
        let (addr, seen) = server(
            200,
            r#"{"slicer":{"found":{"kind":"orcaslicer","name":"OrcaSlicer","version":"2.1.1","path":"C:\\x"},"how":"chosen","chosen":"C:\\x","override":false}}"#.into(),
        )
        .await;
        let program = Path::new(if cfg!(windows) {
            r"C:\Program Files\OrcaSlicer\orca-slicer.exe"
        } else {
            "/opt/OrcaSlicer/orca-slicer"
        });
        let answer = choose(Some(&client(addr)), program).await.unwrap();
        assert_eq!(answer.status, 200);
        assert!(answer.body.contains("\"how\":\"chosen\""));
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 1, "one request");
        let (head, body) = &seen[0];
        assert!(head.starts_with("PUT /v1/slicer HTTP/1.1\r\n"), "{head}");
        assert!(
            head.to_ascii_lowercase()
                .contains(&format!("authorization: bearer {CREDENTIAL}")),
            "the tray credential is added here"
        );
        let sent: serde_json::Value = serde_json::from_slice(body).unwrap();
        assert_eq!(sent, serde_json::json!({ "path": program }));
    }

    #[tokio::test]
    async fn a_refusal_comes_back_as_the_server_said_it() {
        let (addr, _) = server(
            422,
            r#"{"error":{"code":"not_a_slicer","message":"That program is not OrcaSlicer or PrusaSlicer."}}"#.into(),
        )
        .await;
        let answer = choose(Some(&client(addr)), Path::new("/usr/bin/notepad"))
            .await
            .unwrap();
        assert_eq!(answer.status, 422);
        assert!(
            answer
                .body
                .contains("That program is not OrcaSlicer or PrusaSlicer.")
        );

        // An answer that holds the credential is withheld.
        let (addr, _) = server(200, format!("{{\"x\":\"{CREDENTIAL}\"}}")).await;
        let e = choose(Some(&client(addr)), Path::new("/opt/orca-slicer"))
            .await
            .unwrap_err();
        assert_eq!(e.code, "bad_answer");
        // With the server down nothing is sent.
        assert_eq!(
            choose(None, Path::new("/opt/orca-slicer"))
                .await
                .unwrap_err()
                .code,
            "server_down"
        );
    }
}
