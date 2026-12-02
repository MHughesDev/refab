//! The Tauri shell (Windows): the window, the tray icon, start with
//! Windows, one instance, Windows notifications, and the commands the window
//! calls. Every command is a thin wrapper over [`crate::commands`].
//!
//! The window talks only to these commands (ADR-0019): never to the server,
//! a printer or the internet. Secrets typed in the window (an access code,
//! the model API key) arrive as plain strings over Tauri's IPC, are wrapped
//! in [`Secret`] at once, and go to their one destination.

use std::path::PathBuf;
use std::sync::Arc;

use refab_bridge_core::protocol::Secret;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, RunEvent, State, WindowEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt as _};
use tauri_plugin_notification::{ActionPerformed, NotificationExt as _};

use crate::channel::{Notification, NotificationKind};
use crate::commands::{
    self, GrantWithToken, PhoneAccessChange, PrinterRow, QrView, StopResult, TrayStatus, UiError,
};
use crate::host::{BridgeStatus, Host, HostConfig, Notifier};
use crate::http::{Grant, Phone};

/// The argument the autostart entry passes: start in the tray, no window.
const MINIMIZED: &str = "--minimized";

type UiResult<T> = Result<T, UiError>;

struct TauriNotifier(AppHandle);

impl Notifier for TauriNotifier {
    fn notify(&self, title: &str, body: &str) {
        if let Err(e) = self
            .0
            .notification()
            .builder()
            .title(title)
            .body(body)
            .show()
        {
            tracing::warn!(error = %e, "cannot show a Windows notification");
        }
        let _ = self.0.emit("refab://notification", (title, body));
    }

    fn server_notification(&self, n: &Notification) {
        // The text was cleaned when the line was read: nothing secret-shaped.
        let mut toast = self.0.notification().builder().title(&n.title);
        if let Some(detail) = &n.detail {
            toast = toast.body(detail);
        }
        if let Err(e) = toast.extra(KIND, n.kind.as_str()).show() {
            tracing::warn!(error = %e, "cannot show a Windows notification");
        }
        let _ = self.0.emit(
            "refab://notification",
            (&n.title, n.detail.as_deref().unwrap_or("")),
        );
    }
}

/// The notification's kind, kept with the toast for its click.
const KIND: &str = "refab_kind";

/// A click on a notification (Windows reports it while the toast is on
/// screen). `job.awaiting_approval` opens the approval view when there is
/// one: the tray has none (approvals are made on a paired phone), so it
/// opens the tray window, as a click on any other notification does.
fn on_notification_click(app: &AppHandle, action: &ActionPerformed) {
    if action.action_id() != "tap" {
        return;
    }
    let kind = action
        .notification()
        .and_then(|n| n.extra().get(KIND))
        .and_then(|v| v.as_str())
        .map(NotificationKind::parse);
    if kind == Some(NotificationKind::JobAwaitingApproval) {
        tracing::debug!("approval notification clicked; the tray has no approval view");
    }
    show_window(app);
}

fn show_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn data_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Refab")
}

/// The `refab-api` sidecar, installed next to the tray's executable
/// (`bundle.externalBin`).
fn server_program() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("refab-api.exe")))
        .unwrap_or_else(|| PathBuf::from("refab-api.exe"))
}

/// Run the tray app until the person quits.
pub fn run() {
    let app = tauri::Builder::default()
        // First, so a second start only brings the first window forward.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_window(app);
        }))
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            Some(vec![MINIMIZED]),
        ))
        .plugin(tauri_plugin_notification::init())
        .setup(|app| {
            let data = data_dir();
            if let Err(e) = crate::logging::init(&data.join("logs")) {
                eprintln!("cannot open the log file: {e}");
            }
            tracing::info!(version = env!("CARGO_PKG_VERSION"), "Refab tray starting");
            let clicks = app.handle().clone();
            app.notification()
                .on_action(move |action| on_notification_click(&clicks, action))?;
            let notifier: Arc<dyn Notifier> = Arc::new(TauriNotifier(app.handle().clone()));
            let host = tauri::async_runtime::block_on(Host::start(
                HostConfig::for_install(&data, server_program()),
                notifier,
            ))?;
            // Start with Windows: on at the first start; the person can
            // turn it off in the window.
            if !host.inner.settings.get().autostart_initialized {
                if let Err(e) = app.autolaunch().enable() {
                    tracing::warn!(error = %e, "cannot turn start with Windows on");
                }
                let _ = host
                    .inner
                    .settings
                    .update(|s| s.autostart_initialized = true);
            }
            app.manage(host);

            let open = MenuItem::with_id(app, "open", "Open Refab", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit Refab", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &quit])?;
            let mut tray = TrayIconBuilder::with_id("refab")
                .tooltip("Refab")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "open" => show_window(app),
                    "quit" => {
                        let app = app.clone();
                        tauri::async_runtime::spawn(async move {
                            if let Some(host) = app.try_state::<Host>() {
                                host.shutdown().await;
                            }
                            app.exit(0);
                        });
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        show_window(tray.app_handle());
                    }
                });
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.build(app)?;

            if std::env::args().any(|a| a == MINIMIZED)
                && let Some(window) = app.get_webview_window("main")
            {
                let _ = window.hide();
            }
            Ok(())
        })
        // Closing the window keeps the app in the tray (ADR-0019).
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            status,
            printers,
            set_access_code,
            set_allow_auto_approve,
            stop_printer,
            pairing_qr,
            enable_phone_access,
            phones,
            remove_phone,
            rename_phone,
            grants,
            create_grant,
            rotate_grant_token,
            revoke_grant,
            set_model_api_key,
            kill_switch,
            logs,
            pair_bridge,
            autostart_enabled,
            set_autostart,
        ])
        .build(tauri::generate_context!())
        .expect("the tray app starts");
    app.run(|app, event| {
        if let RunEvent::Exit = event
            && let Some(host) = app.try_state::<Host>()
        {
            // Idempotent: after "Quit" this returns at once.
            tauri::async_runtime::block_on(host.shutdown());
        }
    });
}

#[tauri::command]
async fn status(host: State<'_, Host>) -> UiResult<TrayStatus> {
    Ok(commands::status(&host))
}

#[tauri::command]
async fn printers(host: State<'_, Host>) -> UiResult<Vec<PrinterRow>> {
    Ok(commands::printers(&host).await)
}

#[tauri::command]
async fn set_access_code(host: State<'_, Host>, printer_id: String, code: String) -> UiResult<()> {
    commands::set_access_code(&host, &printer_id, Secret::new(code))
}

#[tauri::command]
async fn set_allow_auto_approve(
    host: State<'_, Host>,
    printer_id: String,
    on: bool,
) -> UiResult<bool> {
    commands::set_allow_auto_approve(&host, &printer_id, on)
}

#[tauri::command]
async fn stop_printer(host: State<'_, Host>, printer_id: String) -> UiResult<StopResult> {
    commands::stop_printer(&host, &printer_id).await
}

#[tauri::command]
async fn pairing_qr(host: State<'_, Host>) -> UiResult<QrView> {
    commands::pairing_qr(&host).await
}

#[tauri::command]
async fn enable_phone_access(host: State<'_, Host>, ip: String) -> UiResult<PhoneAccessChange> {
    commands::enable_phone_access(&host, &ip).await
}

#[tauri::command]
async fn phones(host: State<'_, Host>) -> UiResult<Vec<Phone>> {
    commands::phones(&host).await
}

#[tauri::command]
async fn remove_phone(host: State<'_, Host>, phone_id: String) -> UiResult<()> {
    commands::remove_phone(&host, &phone_id).await
}

#[tauri::command]
async fn rename_phone(host: State<'_, Host>, phone_id: String, name: String) -> UiResult<()> {
    commands::rename_phone(&host, &phone_id, &name).await
}

#[tauri::command]
async fn grants(host: State<'_, Host>) -> UiResult<Vec<Grant>> {
    commands::grants(&host).await
}

#[tauri::command]
async fn create_grant(
    host: State<'_, Host>,
    name: String,
    scopes: Vec<String>,
    printers: Option<Vec<String>>,
) -> UiResult<GrantWithToken> {
    commands::create_grant(&host, &name, &scopes, printers.as_deref()).await
}

#[tauri::command]
async fn rotate_grant_token(host: State<'_, Host>, agent_id: String) -> UiResult<String> {
    commands::rotate_grant_token(&host, &agent_id).await
}

#[tauri::command]
async fn revoke_grant(host: State<'_, Host>, agent_id: String) -> UiResult<Grant> {
    commands::revoke_grant(&host, &agent_id).await
}

#[tauri::command]
async fn set_model_api_key(host: State<'_, Host>, value: String) -> UiResult<()> {
    commands::set_model_api_key(&host, Secret::new(value)).await
}

#[tauri::command]
async fn kill_switch(host: State<'_, Host>) -> UiResult<()> {
    commands::kill_switch(&host).await
}

#[tauri::command]
async fn logs(host: State<'_, Host>, lines: usize) -> UiResult<Vec<String>> {
    Ok(commands::logs(&host, lines))
}

#[tauri::command]
async fn pair_bridge(host: State<'_, Host>) -> UiResult<BridgeStatus> {
    commands::pair_bridge(&host).await
}

#[tauri::command]
async fn autostart_enabled(app: AppHandle) -> UiResult<bool> {
    app.autolaunch().is_enabled().map_err(|e| UiError {
        code: "autostart".into(),
        message: e.to_string(),
    })
}

#[tauri::command]
async fn set_autostart(app: AppHandle, on: bool) -> UiResult<bool> {
    let launcher = app.autolaunch();
    let done = if on {
        launcher.enable()
    } else {
        launcher.disable()
    };
    done.and_then(|()| launcher.is_enabled())
        .map_err(|e| UiError {
            code: "autostart".into(),
            message: e.to_string(),
        })
}
