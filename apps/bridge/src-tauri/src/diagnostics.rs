//! Settings › About › `Save diagnostics…` (M4-01; `desktop-app.md`, "Save
//! diagnostics"): one file a person saves to send with a bug report.
//!
//! The shell's `save_diagnostics` checks the press of its own button, then
//! opens Windows' save dialog; cancelling sends and writes nothing. Then
//! [`save`]:
//! 1. gathers what only the tray knows ([`facts`]): the app's version,
//!    Windows' version, the firewall rules, the server's and the bridge's
//!    state, and the last lines of the tray's log (which holds the
//!    server's standard error and the bridge core's lines too), split by
//!    where each line came from and each passed through the log's own
//!    redaction first;
//! 2. sends them to the server's tray-only `POST /v1/diagnostics` on
//!    127.0.0.1, which adds what the server knows and runs the whole
//!    document through its redaction pass (`refab_api::diagnostics`);
//! 3. writes the answer, as indented JSON, to a `.partial` file beside the
//!    chosen one and renames it once complete. An answer that holds the
//!    tray credential is never written.
//!
//! Nothing is sent anywhere else: the one request goes to the server on
//! this PC, and the file stays where the person put it.

use std::path::Path;

use reqwest::Method;
use serde_json::{Value, json};

use crate::commands::UiError;
use crate::http::TrayClient;
use crate::logging;

/// The most lines read from the end of the tray's log; each source keeps
/// at most [`KEEP_LINES`] of them.
pub const READ_LINES: usize = 2000;
/// The most lines sent for each source (the server keeps 500).
pub const KEEP_LINES: usize = 300;

/// Where a log line came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The server's standard error, forwarded (target `refab_api`).
    Server,
    /// The bridge core, its link, gate and drivers.
    Bridge,
    /// The tray itself.
    Tray,
}

/// The tracing target in a formatted log line decides its source.
pub fn source_of(line: &str) -> Source {
    if line.contains(" refab_api:") {
        Source::Server
    } else if [
        " refab_bridge_core",
        " refab_link",
        " refab_gate",
        " refab_driver",
    ]
    .iter()
    .any(|t| line.contains(t))
    {
        Source::Bridge
    } else {
        Source::Tray
    }
}

/// The log lines split by source, the last [`KEEP_LINES`] of each, each
/// through the log's redaction.
pub fn split_logs(lines: &[String]) -> Value {
    let mut server = Vec::new();
    let mut bridge = Vec::new();
    let mut tray = Vec::new();
    for line in lines {
        let clean = logging::redact(line);
        match source_of(line) {
            Source::Server => server.push(clean),
            Source::Bridge => bridge.push(clean),
            Source::Tray => tray.push(clean),
        }
    }
    let last = |v: Vec<String>| {
        let skip = v.len().saturating_sub(KEEP_LINES);
        v.into_iter().skip(skip).collect::<Vec<_>>()
    };
    json!({"server": last(server), "bridge": last(bridge), "tray": last(tray)})
}

/// Windows' product name, version and build, from the registry
/// (`HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion`).
#[cfg(windows)]
pub fn windows_version() -> String {
    use windows_sys::Win32::System::Registry::{
        HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
    };
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }
    let key = wide(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
    let text = |name: &str| -> Option<String> {
        let value = wide(name);
        let mut buf = [0u16; 256];
        let mut size = (buf.len() * 2) as u32;
        // SAFETY: the key and value names are NUL-terminated UTF-16, `buf`
        // is writable for `size` bytes, and RRF_RT_REG_SZ makes Windows
        // NUL-terminate what it writes.
        #[allow(unsafe_code)]
        let rc = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if rc != 0 {
            return None;
        }
        let len = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    };
    let ubr = {
        let value = wide("UBR");
        let mut out: u32 = 0;
        let mut size = 4u32;
        // SAFETY: as above, with a 4-byte DWORD.
        #[allow(unsafe_code)]
        let rc = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&mut out as *mut u32).cast(),
                &mut size,
            )
        };
        (rc == 0).then_some(out)
    };
    let product = text("ProductName").unwrap_or_else(|| "Windows".into());
    let display = text("DisplayVersion").unwrap_or_default();
    let build = text("CurrentBuildNumber").unwrap_or_default();
    let build = match ubr {
        Some(u) if !build.is_empty() => format!("{build}.{u}"),
        _ => build,
    };
    // Windows 11 still reports "Windows 10" as its product name; the build
    // number tells them apart (22000 and later is Windows 11).
    let product = match build.split('.').next().and_then(|b| b.parse::<u32>().ok()) {
        Some(b) if b >= 22_000 => product.replace("Windows 10", "Windows 11"),
        _ => product,
    };
    format!("{product} {display} (build {build})")
        .replace("  ", " ")
        .trim()
        .to_owned()
}

/// Off Windows (development): the OS and architecture.
#[cfg(not(windows))]
pub fn windows_version() -> String {
    format!(
        "not Windows ({} {})",
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}

/// What the tray sends: the body of `POST /v1/diagnostics`.
pub fn facts(host: &crate::host::Host) -> Value {
    let lines = logging::tail(&host.inner.config.logs_dir, READ_LINES);
    json!({
        "app_version": env!("CARGO_PKG_VERSION"),
        "windows": windows_version(),
        "firewall": serde_json::to_value(host.firewall().view()).unwrap_or(Value::Null),
        "server": serde_json::to_value(host.server_status()).unwrap_or(Value::Null),
        "bridge": serde_json::to_value(host.bridge_status()).unwrap_or(Value::Null),
        "logs": split_logs(&lines),
    })
}

fn refuse(code: &str, message: &str) -> UiError {
    UiError {
        code: code.into(),
        message: message.into(),
    }
}

/// Ask the server for the document and write it to `dest`. The tray's
/// `facts` go to 127.0.0.1 only; the file is written through a `.partial`
/// beside `dest`, so a failure leaves nothing.
pub async fn save(client: &TrayClient, facts: Value, dest: &Path) -> Result<(), UiError> {
    let (status, bytes) = client
        .raw(
            Method::POST,
            "/v1/diagnostics",
            Some(facts.to_string().into_bytes()),
        )
        .await
        .map_err(|_| refuse("server_down", "The Refab server on this PC did not answer."))?;
    if client.holds_credential(&bytes) {
        tracing::error!("the diagnostics held the tray credential: not written");
        return Err(refuse(
            "bad_answer",
            "The diagnostics were not written: they held a key.",
        ));
    }
    if !(200..300).contains(&status) {
        let parsed: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        let message = parsed["error"]["message"]
            .as_str()
            .unwrap_or("The server could not make the diagnostics.");
        return Err(refuse("refused", message));
    }
    let answer: Value = serde_json::from_slice(&bytes)
        .map_err(|_| refuse("bad_answer", "The server's answer did not parse."))?;
    let document = answer
        .get("diagnostics")
        .filter(|d| d.is_object())
        .ok_or_else(|| refuse("bad_answer", "The server's answer did not parse."))?;
    let mut text = serde_json::to_string_pretty(document)
        .map_err(|_| refuse("bad_answer", "The server's answer did not parse."))?;
    text.push('\n');
    let partial = dest.with_extension("json.partial");
    let written = async {
        tokio::fs::write(&partial, text.as_bytes()).await?;
        tokio::fs::rename(&partial, dest).await
    }
    .await;
    if written.is_err() {
        let _ = tokio::fs::remove_file(&partial).await;
        return Err(refuse("cannot_write", "Refab cannot save the file there."));
    }
    tracing::info!("diagnostics were saved where the person chose");
    Ok(())
}

/// The file name the save dialog suggests: `refab-diagnostics-<date>.json`.
pub fn suggested_name() -> String {
    format!("refab-diagnostics-{}.json", &crate::data::stamp_now()[..8])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_split_by_their_target() {
        let lines = vec![
            "2026-12-03T10:00:00Z  INFO refab_api: 2026-12-03T10:00:00Z  INFO refab_api::http: request".to_owned(),
            "2026-12-03T10:00:01Z  INFO refab_bridge_core::core: printer idle".to_owned(),
            "2026-12-03T10:00:02Z  WARN refab_link::session: reconnecting".to_owned(),
            "2026-12-03T10:00:03Z  INFO refab_driver_marlin_usb: M115".to_owned(),
            format!("2026-12-03T10:00:04Z  INFO refab_bridge::shell: cred rft.{}", "a1".repeat(32)),
        ];
        let split = split_logs(&lines);
        assert_eq!(split["server"].as_array().unwrap().len(), 1);
        assert_eq!(split["bridge"].as_array().unwrap().len(), 3);
        let tray = split["tray"].as_array().unwrap();
        assert_eq!(tray.len(), 1);
        assert!(tray[0].as_str().unwrap().ends_with("cred <redacted>"));
    }

    #[test]
    fn each_source_keeps_its_last_lines() {
        let lines: Vec<String> = (0..KEEP_LINES + 50)
            .map(|i| format!("x INFO refab_bridge::host: {i}"))
            .collect();
        let split = split_logs(&lines);
        let tray = split["tray"].as_array().unwrap();
        assert_eq!(tray.len(), KEEP_LINES);
        assert!(tray[0].as_str().unwrap().ends_with(": 50"));
    }

    #[test]
    fn the_suggested_name_is_dated_json() {
        let name = suggested_name();
        assert!(name.starts_with("refab-diagnostics-2") && name.ends_with(".json"));
        assert!(!windows_version().is_empty());
    }
}
