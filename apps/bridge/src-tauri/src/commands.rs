//! What the tray window can do: one function per Tauri command, over the
//! [`Host`]. The shell (Windows) only wraps these; they hold no rule of
//! their own beyond checking input.
//!
//! These are the human-only controls of a person at the PC (safety policy,
//! "Human-only actions"). No agent reaches them: agents talk to the server,
//! never to the tray. Secrets (printer access codes, the model API key) come
//! in as [`Secret`] and go to their one destination; a grant token comes out
//! once and is never kept. None is ever logged.

use std::time::Duration;

use refab_bridge_core::TrayError;
use refab_bridge_core::protocol::{AckStatus, PrinterId, Secret};
use serde::Serialize;
use serde_json::Value;

use crate::firewall::FirewallView;
use crate::host::{BridgeStatus, Host, printing};
use crate::http::{ApiError, Grant, Phone, TrayClient};
use crate::lan;
use crate::supervisor::{Change, ServerStatus};
use crate::{logging, qr, stop};

/// The "Allow auto-approve" tick is live from M2-06 (ADR-0023, ADR-0047):
/// off by default, changed only by a person's click in this window (the
/// shell checks the press first).
pub const AUTO_APPROVE_AVAILABLE: bool = true;

/// An error the window shows. Never a secret.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct UiError {
    /// A stable code (`server_down`, `lan_off`, `not_implemented`, …).
    pub code: String,
    /// What to tell the person.
    pub message: String,
}

impl UiError {
    pub(crate) fn new(code: &str, message: impl Into<String>) -> Self {
        UiError {
            code: code.into(),
            message: message.into(),
        }
    }
}

impl From<ApiError> for UiError {
    fn from(e: ApiError) -> Self {
        UiError {
            code: e.code,
            message: e.message,
        }
    }
}

pub(crate) type UiResult<T> = Result<T, UiError>;

fn client(host: &Host) -> UiResult<TrayClient> {
    host.client().ok_or_else(|| {
        UiError::new(
            "server_down",
            "The Refab server is not running right now; it is being restarted.",
        )
    })
}

fn printer_id(s: &str) -> UiResult<PrinterId> {
    PrinterId::parse(s).map_err(|_| UiError::new("bad_request", "not a printer ID"))
}

/// Phone access (the phones' listener).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PhoneAccess {
    /// The listener is on.
    pub on: bool,
    /// Its address, when on.
    pub address: Option<String>,
    /// The PC's private addresses a person can choose from.
    pub choices: Vec<String>,
}

/// Everything the window's status strip shows.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TrayStatus {
    /// The server.
    pub server: ServerStatus,
    /// The bridge.
    pub bridge: BridgeStatus,
    /// Phone access.
    pub phone_access: PhoneAccess,
    /// Refab's Windows Firewall rules (ADR-0048): Home › This PC and the
    /// phone pairing panel.
    pub firewall: FirewallView,
    /// A printer is printing (restarts and updates wait).
    pub printing: bool,
    /// An update waits for the printers, if any.
    pub update_waiting: Option<String>,
    /// The app's version.
    pub version: &'static str,
    /// The welcome screen shows (W-09): the first run is not done yet.
    pub first_run: bool,
}

/// The status.
pub fn status(host: &Host) -> TrayStatus {
    let server = host.server_status();
    let lan = host.supervisor().session().and_then(|s| s.ready.lan);
    let core = host.core();
    let update_waiting = core
        .pending_update()
        .filter(|_| core.update_ready().is_none())
        .map(|u| {
            format!(
                "Version {} is ready; it is installed when no printer is printing.",
                u.version
            )
        });
    TrayStatus {
        server,
        bridge: host.bridge_status(),
        phone_access: PhoneAccess {
            on: lan.is_some(),
            address: lan.map(|a| a.to_string()),
            choices: lan::private_addresses()
                .iter()
                .map(ToString::to_string)
                .collect(),
        },
        firewall: host.firewall().view(),
        printing: printing(&core.snapshot_now()),
        update_waiting,
        version: env!("CARGO_PKG_VERSION"),
        first_run: !host.inner.settings.get().first_run_done,
    }
}

/// One printer, for the window.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PrinterRow {
    /// `prn_…`.
    pub printer_id: String,
    /// Its name (from the server when it is up, else the ID).
    pub name: String,
    /// The bridge core's state (`{"kind": "printing"}`, …).
    pub state: Value,
    /// The job on it.
    pub job_id: Option<String>,
    /// The local "Allow auto-approve" tick.
    pub allow_auto_approve: bool,
    /// Whether the tick can be changed yet (M2).
    pub auto_approve_available: bool,
}

/// The printers this bridge drives, with their state.
pub async fn printers(host: &Host) -> Vec<PrinterRow> {
    let names = match host.client() {
        Some(c) => tokio::time::timeout(Duration::from_secs(2), c.printers())
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default(),
        None => Vec::new(),
    };
    let core = host.core();
    core.snapshot_now()
        .printers
        .into_iter()
        .map(|p| {
            let id = p.printer_id.as_str().to_owned();
            PrinterRow {
                name: names
                    .iter()
                    .find(|n| n.printer_id == id)
                    .map_or_else(|| id.clone(), |n| n.name.clone()),
                state: serde_json::to_value(&p.state).unwrap_or(Value::Null),
                job_id: p.job_id.map(|j| j.as_str().to_owned()),
                allow_auto_approve: core.allow_auto_approve(&p.printer_id),
                auto_approve_available: AUTO_APPROVE_AVAILABLE,
                printer_id: id,
            }
        })
        .collect()
}

/// Store an access code typed on the PC. It goes to the bridge core's DPAPI
/// store only: never to the server, never to a log, never back to the
/// window.
pub fn set_access_code(host: &Host, printer: &str, code: Secret) -> UiResult<()> {
    let printer = printer_id(printer)?;
    let len = code.expose().chars().count();
    if code.expose().trim().is_empty() || len > 256 {
        return Err(UiError::new(
            "bad_request",
            "the access code must be 1 to 256 characters",
        ));
    }
    host.core()
        .set_access_code(&printer, &code)
        .map_err(|e| UiError::new("not_saved", e.to_string()))?;
    tracing::info!(printer = %printer, "access code stored for the printer");
    Ok(())
}

/// The local "Allow auto-approve" tick (tray only, ADR-0023, ADR-0047),
/// from a person's click (the shell checked the press). Unticking it makes
/// every start on the printer ask; it does not end the acknowledgment.
pub fn set_allow_auto_approve(host: &Host, printer: &str, on: bool) -> UiResult<bool> {
    let printer = printer_id(printer)?;
    host.core()
        .set_allow_auto_approve(&printer, on)
        .map_err(|e| UiError::new("not_saved", e.to_string()))?;
    Ok(host.core().allow_auto_approve(&printer))
}

/// The answer to Stop Printer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct StopResult {
    /// The gate accepted it and the stop is on its way to the printer.
    pub accepted: bool,
    /// The gate's answer.
    pub detail: String,
}

/// Stop Printer, from a person at the PC: straight to the core, through its
/// gate; works with the server down.
pub async fn stop_printer(host: &Host, printer: &str) -> UiResult<StopResult> {
    let printer = printer_id(printer)?;
    let ack = stop::tray_stop(host.core(), &printer, &host.inner.clock).await;
    let accepted = ack.status == AckStatus::Accepted;
    let detail = match (&ack.status, ack.detail) {
        (AckStatus::Accepted, _) => "Stop sent to the printer.".to_owned(),
        (_, Some(d)) => d,
        (status, None) => format!("{status:?}"),
    };
    Ok(StopResult { accepted, detail })
}

/// The answer to Reconnect.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReconnectResult {
    /// The core dropped the printer's connection and is connecting again.
    pub accepted: bool,
    /// What happened, in words.
    pub detail: String,
}

/// Reconnect, from a person at the PC: straight to the core, like Stop, so
/// it works with the server down (`desktop-app.md`). Refused
/// `printer_active` while a job is printing on the printer.
pub async fn reconnect_printer(host: &Host, printer: &str) -> UiResult<ReconnectResult> {
    let printer = printer_id(printer)?;
    match host.core().reconnect_printer(&printer).await {
        Ok(()) => Ok(ReconnectResult {
            accepted: true,
            detail: "Reconnecting to the printer.".to_owned(),
        }),
        Err(TrayError::PrinterActive) => Err(UiError::new(
            "printer_active",
            "Not while it is printing: stop the print or let it finish first.",
        )),
        Err(e) => Err(UiError::new("not_found", e.to_string())),
    }
}

/// The pairing QR code, as the window shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct QrView {
    /// The code as an SVG image.
    pub svg: String,
    /// When it expires (RFC 3339).
    pub expires_at: String,
    /// The address the phone connects to.
    pub address: Option<String>,
}

/// A new pairing QR code (any unused one is cancelled). `lan_off` until
/// phone access is on. `remote` is the welcome screen's tick `Also let this
/// phone reach Refab away from home` (W-09, ADR-0058): kept by the server
/// with the code, never in it.
pub async fn pairing_qr(host: &Host, remote: bool) -> UiResult<QrView> {
    let qr_code = client(host)?.pairing_qr(remote).await?;
    Ok(QrView {
        svg: qr::svg(&qr_code.payload)
            .ok_or_else(|| UiError::new("bad_answer", "the QR code could not be drawn"))?,
        expires_at: qr_code.expires_at.to_string(),
        address: qr::address(&qr_code.payload),
    })
}

/// What happened to a phone-access change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PhoneAccessChange {
    /// The server restarts now to apply it.
    pub restarting_now: bool,
    /// What to tell the person.
    pub message: String,
}

/// Turn phone access on at `ip` (one of [`PhoneAccess::choices`]). The
/// server restarts to listen there, never mid-print: the change waits for
/// the printers.
pub async fn enable_phone_access(host: &Host, ip: &str) -> UiResult<PhoneAccessChange> {
    let ip = ip
        .parse()
        .map_err(|_| UiError::new("bad_request", "not an address"))?;
    if !lan::private_addresses().contains(&ip) {
        return Err(UiError::new(
            "bad_request",
            "choose one of this PC's private network addresses",
        ));
    }
    let addr = lan::listener_for(ip)
        .ok_or_else(|| UiError::new("bad_request", "not a private network address"))?;
    host.inner
        .settings
        .update(|s| s.lan_addr = Some(addr))
        .map_err(|e| UiError::new("not_saved", e.to_string()))?;
    host.core().set_server_listeners(crate::host::own_listeners(
        host.inner.config.listen_addr,
        Some(addr),
    ));
    let busy = printing(&host.core().snapshot_now());
    host.supervisor()
        .request(Change::PhoneAccess(Some(addr)))
        .await;
    Ok(PhoneAccessChange {
        restarting_now: !busy,
        message: if busy {
            "A printer is printing. Phone access turns on when it has finished: the server restarts then, never mid-print.".into()
        } else {
            "Turning phone access on: the server restarts now.".into()
        },
    })
}

/// The paired phones.
pub async fn phones(host: &Host) -> UiResult<Vec<Phone>> {
    Ok(client(host)?.phones().await?)
}

/// Remove a paired phone: its credential stops working at once.
pub async fn remove_phone(host: &Host, phone_id: &str) -> UiResult<()> {
    Ok(client(host)?.remove_phone(phone_id).await?)
}

/// Rename a paired phone.
pub async fn rename_phone(host: &Host, phone_id: &str, name: &str) -> UiResult<()> {
    Ok(client(host)?.rename_phone(phone_id, name).await?)
}

/// **Reach from anywhere** on or off (ADR-0055): the firewall rule with one
/// administrator prompt, and the server. Tray only; the shell checks the
/// press of the person's click first.
pub async fn set_remote_link(
    host: &Host,
    enabled: bool,
) -> UiResult<crate::remote_link::SwitchAnswer> {
    let client = host.client();
    crate::remote_link::switch(host.firewall(), client.as_ref(), enabled).await
}

/// A phone's **Remote access** on or off (`remote-link.md`, "Security
/// requirements"): off cuts it off at once.
pub async fn set_phone_remote(host: &Host, phone_id: &str, on: bool) -> UiResult<()> {
    client(host)?.set_phone_remote(phone_id, on).await?;
    tracing::info!(phone_id, on, "a phone's remote access changed in the tray");
    Ok(())
}

/// **Disconnect** a phone connected remotely now.
pub async fn disconnect_remote_phone(host: &Host, phone_id: &str) -> UiResult<()> {
    client(host)?.disconnect_remote(phone_id).await?;
    tracing::info!(
        phone_id,
        "a phone's remote connections were closed in the tray"
    );
    Ok(())
}

/// The agent grants.
pub async fn grants(host: &Host) -> UiResult<Vec<Grant>> {
    Ok(client(host)?.grants().await?)
}

/// A grant and its token, shown once.
#[derive(Serialize)]
pub struct GrantWithToken {
    /// The grant.
    pub grant: Grant,
    /// The token: shown once, never again.
    pub token: String,
}

/// Create an agent grant (`Connect another app`, W-10): a name only; what it
/// may do is the install's agent access level. The token goes to the window
/// once.
pub async fn create_grant(host: &Host, name: &str) -> UiResult<GrantWithToken> {
    let (grant, token) = client(host)?.create_grant(name).await?;
    tracing::info!(agent_id = %grant.agent_id, "agent grant created in the tray");
    Ok(GrantWithToken {
        grant,
        token: token.expose().to_owned(),
    })
}

/// Revoke a grant.
pub async fn revoke_grant(host: &Host, agent_id: &str) -> UiResult<Grant> {
    let client = client(host)?;
    // Revoking Claude on this PC's grant turns it off (W-08). A server
    // without the route has no local grant.
    let local = client
        .local_grant()
        .await
        .ok()
        .flatten()
        .map(|g| g.agent_id);
    let grant = client.revoke_grant(agent_id).await?;
    if local.as_deref() == Some(agent_id) {
        crate::claude::after_local_revoked(host).await;
    }
    Ok(grant)
}

/// Claude on this PC's switch and the Claude apps found (W-08; a read).
pub fn claude_on_this_pc(host: &Host) -> crate::claude::ClaudeStatus {
    crate::claude::status(host)
}

/// `Let Claude on this PC use Refab` (W-08): the person's press, checked by
/// the shell first.
pub async fn set_claude_on_this_pc(host: &Host, on: bool) -> UiResult<crate::claude::ClaudeStatus> {
    crate::claude::set(host, on).await
}

/// Store the user's model API key (the Assistant's), in the server's DPAPI
/// store.
pub async fn set_model_api_key(host: &Host, value: Secret) -> UiResult<serde_json::Value> {
    if value.expose().trim().is_empty() {
        return Err(UiError::new("bad_request", "the key is empty"));
    }
    let client = client(host)?;
    client.put_secret("model-api-key", &value).await?;
    drop(value);
    // W-11 (ADR-0060 item 8): the same press checks the connection at once,
    // from Rust with the tray credential; the key never comes back. A failed
    // check does not undo the save: its outcome is answered.
    let check = match client
        .raw(reqwest::Method::POST, "/v1/assistant/check", None)
        .await
    {
        Ok((200, body)) => serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null),
        Ok((_, body)) => {
            let error = serde_json::from_slice::<serde_json::Value>(&body)
                .ok()
                .map(|v| v["error"].clone())
                .filter(|e| e.is_object())
                .unwrap_or_else(|| serde_json::json!({"code": "check_failed", "message": "The connection could not be checked."}));
            serde_json::json!({ "error": error })
        }
        Err(e) => serde_json::json!({"error": {"code": e.code, "message": e.message}}),
    };
    Ok(serde_json::json!({ "saved": true, "check": check }))
}

/// The kill switch. Until M1-10 the server answers `501`; say so plainly.
pub async fn kill_switch(host: &Host) -> UiResult<()> {
    let client = client(host)?;
    match client.kill_switch().await {
        Ok(()) => {
            // Stop everything also turns the remote link off (ADR-0055).
            crate::remote_link::link_off_after_stop(&client).await;
            Ok(())
        }
        Err(e) if e.status == Some(501) => Err(UiError::new(
            "not_implemented",
            "The kill switch is not active yet: it arrives with work package M1-10. Use Stop Printer on each printer.",
        )),
        Err(e) => Err(e.into()),
    }
}

/// The last lines of the log.
pub fn logs(host: &Host, lines: usize) -> Vec<String> {
    logging::tail(&host.inner.config.logs_dir, lines.min(2000))
}

/// Pair the bridge with the local server again.
pub async fn pair_bridge(host: &Host) -> UiResult<BridgeStatus> {
    host.pair_bridge_now()
        .await
        .map_err(|e| UiError::new("pairing_failed", e))
}

/// The window's own settings (`desktop-app.md`, Settings › General).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WindowSettings {
    /// Closing the window hides it and Refab keeps running.
    pub keep_running_when_closed: bool,
}

/// The window's own settings.
pub fn window_settings(host: &Host) -> WindowSettings {
    WindowSettings {
        keep_running_when_closed: host.inner.settings.get().keep_running_when_closed,
    }
}

/// The welcome screen's `Done` (W-09): the first run is done, so the
/// window opens on Home from now on (`Set up` opens it again).
pub fn finish_first_run(host: &Host) -> UiResult<()> {
    host.inner
        .settings
        .update(|s| s.first_run_done = true)
        .map_err(|e| UiError::new("not_saved", e.to_string()))
}

/// `Fix` in Home › This PC (ADR-0048): Refab's firewall rules added again
/// through Windows' administrator prompt, then read again. Tray only; the
/// shell checks the press of its own button first.
pub async fn fix_firewall(host: &Host) -> UiResult<FirewallView> {
    host.firewall().fix().await
}
