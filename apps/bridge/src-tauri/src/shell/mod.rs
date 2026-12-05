//! The Tauri shell (Windows): the window, the tray icon, start with
//! Windows, one instance, Windows notifications, and the commands the window
//! calls. Every command is a thin wrapper over [`crate::commands`] and
//! [`crate::window`].
//!
//! The window talks only to these commands (ADR-0019, ADR-0035): never to
//! the server, a printer or the internet. The commands are exactly
//! [`crate::window::COMMANDS`]; the capability file allows exactly these.
//! Each command that acts takes the press of its own control
//! (`activation`) and checks it first ([`crate::window::activation`]).
//! Secrets typed in the window (an access code, the model API key) arrive
//! as plain strings over Tauri's IPC, are wrapped in [`Secret`] at once,
//! and go to their one destination. The tray credential never leaves Rust.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use refab_bridge_core::protocol::Secret;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, RunEvent, State, WindowEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt as _};
use tauri_plugin_dialog::DialogExt as _;
use tauri_plugin_notification::{ActionPerformed, NotificationExt as _};

use crate::channel::{Notification, NotificationKind};
use crate::commands::{
    self, GrantWithToken, PhoneAccessChange, PrinterRow, QrView, StopResult, TrayStatus, UiError,
    WindowSettings,
};
use crate::engine_pack::{Action, EngineStatus, ScanEngine};
use crate::host::{BridgeStatus, Host, HostConfig, Notifier};
use crate::http::{Grant, Phone};
use crate::updater::settings::UpdaterSettingsStore;
use crate::updater::tauri::TauriSource;
use crate::updater::{HostMachine, UpdateStatus, Updater, UpdaterConfig};
use crate::window::activation::{Activation, ActivationGuard};
use crate::window::assistant::{self, AssistantLink};
use crate::window::desk::{self, ActivityFilter};
use crate::window::extension::{self, AddedToClaudeDesktop};
use crate::window::gateway::{self, WindowAnswer, WindowRequest};
use crate::window::lifecycle::{self, QuitQuestion, WindowControl};
use crate::window::projects::{self, Exported};
use crate::window::slicer;

/// The argument the autostart entry passes: start in the tray, no window.
const MINIMIZED: &str = "--minimized";

/// The event that shows the quit question in the window.
const CONFIRM_QUIT: &str = "refab://confirm-quit";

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
/// screen) opens the window; an approval shows on Home's `Needs your OK`.
fn on_notification_click(app: &AppHandle, action: &ActionPerformed) {
    if action.action_id() != "tap" {
        return;
    }
    let kind = action
        .notification()
        .and_then(|n| n.extra().get(KIND))
        .and_then(|v| v.as_str())
        .map(NotificationKind::parse);
    show_window(app);
    if kind == Some(NotificationKind::Approval) {
        let _ = app.emit("refab://open", "home");
    }
    if kind == Some(NotificationKind::RemoteConnected) {
        let _ = app.emit("refab://open", "connections");
    }
}

fn show_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// The window and the app, for [`lifecycle`].
struct Shell(AppHandle);

impl WindowControl for Shell {
    fn hide(&self) {
        if let Some(window) = self.0.get_webview_window("main") {
            let _ = window.hide();
        }
    }

    fn ask_to_quit(&self, question: &QuitQuestion) {
        show_window(&self.0);
        let _ = self.0.emit(CONFIRM_QUIT, question);
    }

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
    }

    fn quit(&self) {
        let app = self.0.clone();
        tauri::async_runtime::spawn(async move {
            if let Some(host) = app.try_state::<Host>() {
                host.shutdown().await;
            }
            app.exit(0);
        });
    }
}

/// The data folder (`%LOCALAPPDATA%\Refab Data`; ADR-0044), after moving an
/// earlier install's data out of the install folder.
fn data_dir() -> crate::data_folder::Chosen {
    crate::data_folder::choose(
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from),
        std::env::var_os("REFAB_DATA_DIR").map(PathBuf::from),
    )
}

/// The `refab-api` sidecar, installed next to the tray's executable
/// (`bundle.externalBin`).
fn server_program() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("refab-api.exe")))
        .unwrap_or_else(|| PathBuf::from("refab-api.exe"))
}

/// The install folder: the one holding the tray's program (and the
/// server's, `engines\` and `workers\`).
fn install_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// `Stop everything` from the tray menu: the kill switch, a person's click
/// on the tray's own menu (no agent reaches it).
fn stop_everything(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let Some(host) = app.try_state::<Host>() else {
            return;
        };
        let shell = Shell(app.clone());
        match commands::kill_switch(&host).await {
            Ok(()) => shell.notify(
                "Kill switch on",
                "Every print was stopped and every agent paused. Release it in Refab when you are ready.",
            ),
            Err(e) => shell.notify("The kill switch did not engage", &e.message),
        }
        let _ = app.emit("refab://refresh", ());
    });
}

/// Keep the tray icon's tooltip on the overall state.
fn watch_tray_state(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut last = None;
        loop {
            if let Some(host) = app.try_state::<Host>() {
                let state = crate::window::tray_state(
                    &host.server_status(),
                    host.bridge_status().paired,
                    &host.core().snapshot_now(),
                );
                if last != Some(state)
                    && let Some(tray) = app.tray_by_id("refab")
                {
                    let _ = tray.set_tooltip(Some(state.tooltip()));
                    last = Some(state);
                }
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });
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
        // Rust opens the save and open dialogs; the window is granted none
        // of the plugin's commands (capabilities/default.json).
        .plugin(tauri_plugin_dialog::init())
        // Updates (releases.md, "Updates"): reached only from Rust
        // (`crate::updater`); the window has no updater permission.
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            // The data folder, beside the install folder (ADR-0044): an
            // earlier install's data moves there before the log opens.
            let chosen = data_dir();
            let data = chosen.dir;
            if let Err(e) = crate::logging::init(&data.join("logs")) {
                eprintln!("cannot open the log file: {e}");
            }
            tracing::info!(version = env!("CARGO_PKG_VERSION"), "Refab tray starting");
            for note in &chosen.notes {
                tracing::info!(folder = %data.display(), "data folder: {note}");
            }
            let clicks = app.handle().clone();
            app.notification()
                .on_action(move |action| on_notification_click(&clicks, action))?;
            let notifier: Arc<dyn Notifier> = Arc::new(TauriNotifier(app.handle().clone()));
            let host = tauri::async_runtime::block_on(Host::start(
                HostConfig::for_install(&data, server_program()),
                notifier,
            ))?;
            // Start with Windows: on at the first start; the person can
            // turn it off in the window. The first run opens the window.
            let first_run = !host.inner.settings.get().autostart_initialized;
            if first_run {
                if let Err(e) = app.autolaunch().enable() {
                    tracing::warn!(error = %e, "cannot turn start with Windows on");
                }
                let _ = host
                    .inner
                    .settings
                    .update(|s| s.autostart_initialized = true);
            }
            let updater = Updater::new(
                UpdaterConfig::for_this_build(),
                Arc::new(TauriSource::new(app.handle().clone())),
                Arc::new(HostMachine::new(host.clone())),
                UpdaterSettingsStore::open(data.join("updater.json")),
            );
            // The checks run on Tauri's runtime: 10 minutes after start-up,
            // then daily, while the setting is on.
            {
                let updater = updater.clone();
                tauri::async_runtime::spawn(async move {
                    if let Some(schedule) = updater.spawn_schedule() {
                        let _ = schedule.await;
                    }
                });
            }
            app.manage(host);
            app.manage(updater);
            app.manage(ActivationGuard::new());
            app.manage(AssistantLink::new());
            // The scan engine (P1-26): this build's values and this
            // version's release only.
            app.manage(Arc::new(ScanEngine::for_install(&install_dir())));

            let open = MenuItem::with_id(app, "open", "Open Refab", true, None::<&str>)?;
            let stop = MenuItem::with_id(app, "stop", "Stop everything", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit Refab", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &stop, &quit])?;
            let mut tray = TrayIconBuilder::with_id("refab")
                .tooltip("Refab")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "open" => show_window(app),
                    "stop" => stop_everything(app),
                    "quit" => {
                        let app = app.clone();
                        tauri::async_runtime::spawn(async move {
                            let active = match app.try_state::<Host>() {
                                Some(host) => crate::window::active_printers(&host).await,
                                None => Vec::new(),
                            };
                            lifecycle::on_quit(&Shell(app.clone()), &active);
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
            watch_tray_state(app.handle());

            // Started by Windows at sign-in: the tray only. The first run
            // after install opens the window.
            if std::env::args().any(|a| a == MINIMIZED)
                && !first_run
                && let Some(window) = app.get_webview_window("main")
            {
                let _ = window.hide();
            }
            Ok(())
        })
        // Closing the window hides it; the server and the bridge keep
        // running (desktop-app.md, "Running in the background").
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let app = window.app_handle().clone();
                tauri::async_runtime::spawn(async move {
                    let Some(host) = app.try_state::<Host>() else {
                        return;
                    };
                    let keep = host.inner.settings.get().keep_running_when_closed;
                    let active = if keep {
                        Vec::new()
                    } else {
                        crate::window::active_printers(&host).await
                    };
                    lifecycle::on_close(&Shell(app.clone()), keep, &active);
                });
            }
        })
        .invoke_handler(tauri::generate_handler![
            status,
            printers,
            phones,
            grants,
            logs,
            autostart_enabled,
            window_settings,
            pairing_qr,
            project_file,
            update_status,
            api,
            assistant_connect,
            assistant_send,
            stop_printer,
            set_access_code,
            add_network_printer,
            set_allow_auto_approve,
            enable_phone_access,
            remove_phone,
            rename_phone,
            create_grant,
            rotate_grant_token,
            revoke_grant,
            set_model_api_key,
            pair_bridge,
            set_autostart,
            set_keep_running,
            finish_first_run,
            quit_app,
            export_project,
            import_project,
            show_in_folder,
            check_for_updates,
            set_update_check_daily,
            install_update,
            install_update_when_idle,
            cancel_update_wait,
            install_info,
            third_party_notices,
            print_file,
            print_again,
            export_activity,
            back_up,
            restore_backup,
            open_data_folder,
            restart_server,
            save_support_bundle,
            set_openai_compatible_api_key,
            remove_model_api_key,
            copy_secret_text,
            add_to_claude_desktop,
            scan_engine,
            add_scan_engine,
            update_scan_engine,
            remove_scan_engine,
            fix_firewall,
            choose_slicer,
            save_diagnostics,
            set_remote_link,
            set_phone_remote,
            disconnect_remote_phone,
            claude_on_this_pc,
            set_claude_on_this_pc,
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

/// The press behind a command that acts, checked before anything else.
fn pressed(
    guard: &ActivationGuard,
    command: &str,
    activation: Option<&Activation>,
) -> UiResult<()> {
    guard.require(command, activation)
}

// --- Reads ----------------------------------------------------------------

#[tauri::command]
async fn status(host: State<'_, Host>) -> UiResult<TrayStatus> {
    Ok(commands::status(&host))
}

#[tauri::command]
async fn printers(host: State<'_, Host>) -> UiResult<Vec<PrinterRow>> {
    Ok(commands::printers(&host).await)
}

#[tauri::command]
async fn phones(host: State<'_, Host>) -> UiResult<Vec<Phone>> {
    commands::phones(&host).await
}

#[tauri::command]
async fn grants(host: State<'_, Host>) -> UiResult<Vec<Grant>> {
    commands::grants(&host).await
}

#[tauri::command]
async fn logs(host: State<'_, Host>, lines: usize) -> UiResult<Vec<String>> {
    Ok(commands::logs(&host, lines))
}

#[tauri::command]
async fn autostart_enabled(app: AppHandle) -> UiResult<bool> {
    app.autolaunch().is_enabled().map_err(|e| UiError {
        code: "autostart".into(),
        message: e.to_string(),
    })
}

#[tauri::command]
async fn window_settings(host: State<'_, Host>) -> UiResult<WindowSettings> {
    Ok(commands::window_settings(&host))
}

#[tauri::command]
async fn pairing_qr(host: State<'_, Host>, remote: Option<bool>) -> UiResult<QrView> {
    commands::pairing_qr(&host, remote.unwrap_or(false)).await
}

#[tauri::command]
async fn update_status(updater: State<'_, Updater>) -> UiResult<UpdateStatus> {
    Ok(updater.status())
}

// --- The server, through the gateway -----------------------------------------

#[tauri::command]
async fn api(
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    request: WindowRequest,
    activation: Option<Activation>,
) -> UiResult<WindowAnswer> {
    let client = host.client();
    gateway::forward(client.as_ref(), &guard, &request, activation.as_ref()).await
}

// --- The Assistant's app socket, held here (W-06) -----------------------------

/// Whether the Assistant's socket is open now.
#[derive(serde::Serialize)]
struct LinkState {
    open: bool,
}

/// Start the window's app socket (once) and say whether it is open. Frames
/// reach the window as [`assistant::EVENT`]; the tray credential stays here.
#[tauri::command]
async fn assistant_connect(app: AppHandle, link: State<'_, AssistantLink>) -> UiResult<LinkState> {
    let source_app = app.clone();
    let source: assistant::ClientSource = Arc::new(move || {
        source_app
            .try_state::<Host>()
            .and_then(|host| host.client())
    });
    let sink: assistant::Sink = Arc::new(move |frame| {
        let _ = app.emit(assistant::EVENT, frame);
    });
    link.start(source, sink);
    Ok(LinkState {
        open: link.is_open(),
    })
}

// --- Commands that act: each needs its own press ------------------------------

/// One chat message or agent-card action, with the press of `Send` or the
/// card's own button. Sent only while the socket is open; never queued.
#[tauri::command]
async fn assistant_send(
    link: State<'_, AssistantLink>,
    guard: State<'_, ActivationGuard>,
    frame: serde_json::Value,
    activation: Option<Activation>,
) -> UiResult<()> {
    pressed(&guard, "assistant_send", activation.as_ref())?;
    link.send(&frame)
}

#[tauri::command]
async fn stop_printer(
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    printer_id: String,
    activation: Option<Activation>,
) -> UiResult<StopResult> {
    pressed(&guard, "stop_printer", activation.as_ref())?;
    commands::stop_printer(&host, &printer_id).await
}

#[tauri::command]
async fn set_access_code(
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    printer_id: String,
    code: String,
    activation: Option<Activation>,
) -> UiResult<()> {
    let code = Secret::new(code);
    pressed(&guard, "set_access_code", activation.as_ref())?;
    commands::set_access_code(&host, &printer_id, code)
}

/// Add a network printer with the key from the window's own secret field: the
/// key goes from here to the server once and never back to the web view.
#[tauri::command]
async fn add_network_printer(
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    request: String,
    key: String,
    activation: Option<Activation>,
) -> UiResult<WindowAnswer> {
    let key = Secret::new(key);
    pressed(&guard, "add_network_printer", activation.as_ref())?;
    let client = host.client();
    gateway::add_network_printer(client.as_ref(), &request, &key).await
}

#[tauri::command]
async fn set_allow_auto_approve(
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    printer_id: String,
    on: bool,
    activation: Option<Activation>,
) -> UiResult<bool> {
    pressed(&guard, "set_allow_auto_approve", activation.as_ref())?;
    commands::set_allow_auto_approve(&host, &printer_id, on)
}

#[tauri::command]
async fn enable_phone_access(
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    ip: String,
    activation: Option<Activation>,
) -> UiResult<PhoneAccessChange> {
    pressed(&guard, "enable_phone_access", activation.as_ref())?;
    commands::enable_phone_access(&host, &ip).await
}

#[tauri::command]
async fn remove_phone(
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    phone_id: String,
    activation: Option<Activation>,
) -> UiResult<()> {
    pressed(&guard, "remove_phone", activation.as_ref())?;
    commands::remove_phone(&host, &phone_id).await
}

#[tauri::command]
async fn rename_phone(
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    phone_id: String,
    name: String,
    activation: Option<Activation>,
) -> UiResult<()> {
    pressed(&guard, "rename_phone", activation.as_ref())?;
    commands::rename_phone(&host, &phone_id, &name).await
}

#[tauri::command]
async fn create_grant(
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    name: String,
    scopes: Vec<String>,
    printers: Option<Vec<String>>,
    activation: Option<Activation>,
) -> UiResult<GrantWithToken> {
    pressed(&guard, "create_grant", activation.as_ref())?;
    commands::create_grant(&host, &name, &scopes, printers.as_deref()).await
}

#[tauri::command]
async fn rotate_grant_token(
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    agent_id: String,
    activation: Option<Activation>,
) -> UiResult<String> {
    pressed(&guard, "rotate_grant_token", activation.as_ref())?;
    commands::rotate_grant_token(&host, &agent_id).await
}

#[tauri::command]
async fn revoke_grant(
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    agent_id: String,
    activation: Option<Activation>,
) -> UiResult<Grant> {
    pressed(&guard, "revoke_grant", activation.as_ref())?;
    commands::revoke_grant(&host, &agent_id).await
}

#[tauri::command]
async fn set_model_api_key(
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    value: String,
    activation: Option<Activation>,
) -> UiResult<()> {
    let value = Secret::new(value);
    pressed(&guard, "set_model_api_key", activation.as_ref())?;
    commands::set_model_api_key(&host, value).await
}

#[tauri::command]
async fn pair_bridge(
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    activation: Option<Activation>,
) -> UiResult<BridgeStatus> {
    pressed(&guard, "pair_bridge", activation.as_ref())?;
    commands::pair_bridge(&host).await
}

#[tauri::command]
async fn set_autostart(
    app: AppHandle,
    guard: State<'_, ActivationGuard>,
    on: bool,
    activation: Option<Activation>,
) -> UiResult<bool> {
    pressed(&guard, "set_autostart", activation.as_ref())?;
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

#[tauri::command]
async fn set_keep_running(
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    on: bool,
    activation: Option<Activation>,
) -> UiResult<WindowSettings> {
    pressed(&guard, "set_keep_running", activation.as_ref())?;
    commands::set_keep_running(&host, on)
}

/// `Done` on the welcome screen (W-09).
#[tauri::command]
async fn finish_first_run(
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    activation: Option<Activation>,
) -> UiResult<()> {
    pressed(&guard, "finish_first_run", activation.as_ref())?;
    commands::finish_first_run(&host)
}

/// `Quit anyway` in the quit question: stops the server and the bridge,
/// then exits.
#[tauri::command]
async fn quit_app(
    app: AppHandle,
    guard: State<'_, ActivationGuard>,
    activation: Option<Activation>,
) -> UiResult<()> {
    pressed(&guard, "quit_app", activation.as_ref())?;
    Shell(app).quit();
    Ok(())
}

// --- Projects (P1-16): files, export, import, Show in folder -----------------

/// A project file's bytes for the 3D view and the photos, answered as raw
/// bytes (an `ArrayBuffer` in the window). A read.
#[tauri::command]
async fn project_file(host: State<'_, Host>, file_id: String) -> UiResult<tauri::ipc::Response> {
    let client = host.client();
    let bytes = projects::file_content(client.as_ref(), &file_id).await?;
    Ok(tauri::ipc::Response::new(bytes))
}

/// Windows' save dialog (with `name` suggested) or open dialog for a
/// `.refab` file; `None` when the person cancels.
async fn choose_refab(app: &AppHandle, save_as: Option<String>) -> Option<PathBuf> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let dialog = app.dialog().file().add_filter("Refab project", &["refab"]);
    match save_as {
        Some(name) => dialog.set_file_name(name).save_file(move |p| {
            let _ = tx.send(p);
        }),
        None => dialog.pick_file(move |p| {
            let _ = tx.send(p);
        }),
    }
    rx.await.ok().flatten().and_then(|p| p.into_path().ok())
}

/// `Export…`: the save dialog, then the export streamed to the chosen file.
/// `None` when the person cancels the dialog: nothing is sent.
#[tauri::command]
async fn export_project(
    app: AppHandle,
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    project_id: String,
    name: String,
    activation: Option<Activation>,
) -> UiResult<Option<Exported>> {
    pressed(&guard, "export_project", activation.as_ref())?;
    let Some(dest) = choose_refab(&app, Some(projects::export_file_name(&name))).await else {
        return Ok(None);
    };
    let client = host.client();
    projects::export_to(client.as_ref(), &project_id, &dest)
        .await
        .map(Some)
}

/// `Import…`: the open dialog, then the file as the body of
/// `POST /v1/projects/import`; the server checks it. `None` when the person
/// cancels the dialog: nothing is sent.
#[tauri::command]
async fn import_project(
    app: AppHandle,
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    activation: Option<Activation>,
) -> UiResult<Option<WindowAnswer>> {
    pressed(&guard, "import_project", activation.as_ref())?;
    let Some(source) = choose_refab(&app, None).await else {
        return Ok(None);
    };
    let client = host.client();
    projects::import_from(client.as_ref(), &source)
        .await
        .map(Some)
}

/// `Show in folder`: Explorer with the file selected. The path comes from
/// the project's manifest on the server, never from the window.
#[tauri::command]
async fn show_in_folder(
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    project_id: String,
    file_id: String,
    activation: Option<Activation>,
) -> UiResult<()> {
    pressed(&guard, "show_in_folder", activation.as_ref())?;
    let client = host.client();
    let path =
        projects::file_on_disk(client.as_ref(), host.data_dir(), &project_id, &file_id).await?;
    use std::os::windows::process::CommandExt as _;
    std::process::Command::new("explorer.exe")
        .raw_arg(format!("/select,\"{}\"", path.display()))
        .spawn()
        .map(drop)
        .map_err(|_| UiError {
            code: "cannot_open".into(),
            message: "Refab could not open the folder.".into(),
        })
}

// --- Updates (releases.md, "Updates"): each a press in Settings → Updates ---

/// `Check now`: reads `latest.json`; never downloads or installs.
#[tauri::command]
async fn check_for_updates(
    updater: State<'_, Updater>,
    guard: State<'_, ActivationGuard>,
    activation: Option<Activation>,
) -> UiResult<UpdateStatus> {
    pressed(&guard, "check_for_updates", activation.as_ref())?;
    Ok(updater.check_now().await)
}

/// `Check for updates daily`.
#[tauri::command]
async fn set_update_check_daily(
    updater: State<'_, Updater>,
    guard: State<'_, ActivationGuard>,
    on: bool,
    activation: Option<Activation>,
) -> UiResult<UpdateStatus> {
    pressed(&guard, "set_update_check_daily", activation.as_ref())?;
    updater.set_check_daily(on)
}

/// `Install`: refused while a printer is active, with one line naming it.
/// When it works, the app exits and the installer starts the new version.
#[tauri::command]
async fn install_update(
    updater: State<'_, Updater>,
    guard: State<'_, ActivationGuard>,
    activation: Option<Activation>,
) -> UiResult<UpdateStatus> {
    pressed(&guard, "install_update", activation.as_ref())?;
    updater.install().await
}

/// `Install when idle`: waits until no printer is active, then installs
/// once.
#[tauri::command]
async fn install_update_when_idle(
    updater: State<'_, Updater>,
    guard: State<'_, ActivationGuard>,
    activation: Option<Activation>,
) -> UiResult<UpdateStatus> {
    pressed(&guard, "install_update_when_idle", activation.as_ref())?;
    updater.install_when_idle().await
}

/// `Don't wait`: stop waiting to install; the update stays offered.
#[tauri::command]
async fn cancel_update_wait(
    updater: State<'_, Updater>,
    guard: State<'_, ActivationGuard>,
    activation: Option<Activation>,
) -> UiResult<UpdateStatus> {
    pressed(&guard, "cancel_update_wait", activation.as_ref())?;
    Ok(updater.cancel_wait().await)
}

// --- W-04: Jobs, Activity, Settings › Data, Diagnostics and Assistant -------

/// This install's folder, version, server path and port (no secret).
#[tauri::command]
async fn install_info(host: State<'_, Host>) -> UiResult<desk::InstallInfo> {
    Ok(desk::install_info(&host))
}

/// The install's THIRD-PARTY-NOTICES.txt (Settings › About; P1-23): read
/// from Tauri's resource folder, the install folder. No argument.
#[tauri::command]
async fn third_party_notices(app: AppHandle) -> UiResult<desk::Notices> {
    let dir = app.path().resource_dir().ok();
    tauri::async_runtime::spawn_blocking(move || desk::third_party_notices(dir.as_deref()))
        .await
        .map_err(|_| UiError {
            code: "not_found".into(),
            message: "The licence list cannot be read.".into(),
        })?
}

/// The open or save dialog with one filter; `None` when cancelled.
async fn choose_file(
    app: &AppHandle,
    filter: (&str, &[&str]),
    save_as: Option<String>,
) -> Option<PathBuf> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let dialog = app.dialog().file().add_filter(filter.0, filter.1);
    match save_as {
        Some(name) => dialog.set_file_name(name).save_file(move |p| {
            let _ = tx.send(p);
        }),
        None => dialog.pick_file(move |p| {
            let _ = tx.send(p);
        }),
    }
    rx.await.ok().flatten().and_then(|p| p.into_path().ok())
}

/// `Print a file`: the open dialog, then upload, create the job and ask
/// for approval. Never approves. `None` when the person cancels.
#[tauri::command]
async fn print_file(
    app: AppHandle,
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    printer_id: String,
    activation: Option<Activation>,
) -> UiResult<Option<serde_json::Value>> {
    pressed(&guard, "print_file", activation.as_ref())?;
    let filter = (
        "G-code or model",
        &[
            "gcode", "gco", "g", "bgcode", "stl", "3mf", "obj", "step", "stp",
        ][..],
    );
    let Some(source) = choose_file(&app, filter, None).await else {
        return Ok(None);
    };
    let client = host.client();
    desk::print_file(
        client.as_ref(),
        &source,
        &printer_id,
        desk::SLICE_WAIT,
        Duration::from_secs(2),
    )
    .await
    .map(Some)
}

/// `Print again`: the same file and printer as a finished job; asks for
/// approval, never approves.
#[tauri::command]
async fn print_again(
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    job_id: String,
    activation: Option<Activation>,
) -> UiResult<serde_json::Value> {
    pressed(&guard, "print_again", activation.as_ref())?;
    let client = host.client();
    desk::print_again(
        client.as_ref(),
        &job_id,
        desk::SLICE_WAIT,
        Duration::from_secs(2),
    )
    .await
}

/// `Export CSV…`: the save dialog, then every matching entry.
#[tauri::command]
async fn export_activity(
    app: AppHandle,
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    filter: ActivityFilter,
    activation: Option<Activation>,
) -> UiResult<Option<usize>> {
    pressed(&guard, "export_activity", activation.as_ref())?;
    let name = format!("refab-activity-{}.csv", &crate::data::stamp_now()[..8]);
    let Some(dest) = choose_file(&app, ("CSV", &["csv"]), Some(name)).await else {
        return Ok(None);
    };
    let client = host.client();
    desk::export_activity(client.as_ref(), &filter, &dest)
        .await
        .map(Some)
}

/// `Back up now`: the save dialog, then the archive streamed to it.
#[tauri::command]
async fn back_up(
    app: AppHandle,
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    activation: Option<Activation>,
) -> UiResult<Option<u64>> {
    pressed(&guard, "back_up", activation.as_ref())?;
    let name = format!("refab-backup-{}.zip", &crate::data::stamp_now()[..8]);
    let Some(dest) = choose_file(&app, ("Refab back-up", &["zip"]), Some(name)).await else {
        return Ok(None);
    };
    let client = host.client();
    desk::back_up(client.as_ref(), &dest).await.map(Some)
}

/// `Restore…` (after the window asked first): the open dialog, the archive
/// to the server, which stages it; then, with every printer idle, the
/// server restarts with the staged data.
#[tauri::command]
async fn restore_backup(
    app: AppHandle,
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    activation: Option<Activation>,
) -> UiResult<Option<serde_json::Value>> {
    pressed(&guard, "restore_backup", activation.as_ref())?;
    let Some(source) = choose_file(&app, ("Refab back-up", &["zip"]), None).await else {
        return Ok(None);
    };
    let client = host.client();
    let staged = desk::restore_backup(client.as_ref(), &source).await?;
    desk::apply_restore(&host).await?;
    Ok(Some(staged))
}

/// `Open folder`: the data folder in Explorer.
#[tauri::command]
async fn open_data_folder(
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    activation: Option<Activation>,
) -> UiResult<()> {
    pressed(&guard, "open_data_folder", activation.as_ref())?;
    std::process::Command::new("explorer.exe")
        .arg(host.data_dir())
        .spawn()
        .map(drop)
        .map_err(|_| UiError {
            code: "cannot_open".into(),
            message: "Refab could not open the folder.".into(),
        })
}

/// `Restart server`: refused while a printer is active.
#[tauri::command]
async fn restart_server(
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    activation: Option<Activation>,
) -> UiResult<()> {
    pressed(&guard, "restart_server", activation.as_ref())?;
    desk::restart_server(&host).await
}

/// `Save support bundle…`: logs and versions, no secrets, no model files.
#[tauri::command]
async fn save_support_bundle(
    app: AppHandle,
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    activation: Option<Activation>,
) -> UiResult<Option<()>> {
    pressed(&guard, "save_support_bundle", activation.as_ref())?;
    let name = format!("refab-support-{}.zip", &crate::data::stamp_now()[..8]);
    let Some(dest) = choose_file(&app, ("Zip", &["zip"]), Some(name)).await else {
        return Ok(None);
    };
    desk::save_support_bundle(&host, &dest).await.map(Some)
}

/// `Save diagnostics…` (Settings › About; M4-01): the press, then the save
/// dialog, then the server's redacted diagnostics written there. Cancelling
/// sends and writes nothing.
#[tauri::command]
async fn save_diagnostics(
    app: AppHandle,
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    activation: Option<Activation>,
) -> UiResult<Option<()>> {
    pressed(&guard, "save_diagnostics", activation.as_ref())?;
    let name = crate::diagnostics::suggested_name();
    let Some(dest) = choose_file(&app, ("JSON", &["json"]), Some(name)).await else {
        return Ok(None);
    };
    let client = host.client().ok_or_else(|| UiError {
        code: "server_down".into(),
        message: "The Refab server is not running right now, so the diagnostics cannot be made."
            .into(),
    })?;
    let facts = crate::diagnostics::facts(&host);
    crate::diagnostics::save(&client, facts, &dest)
        .await
        .map(Some)
}

/// The OpenAI-compatible key, saved for the saved address's origin. The
/// value goes from the window's secret field to the server, nowhere else.
#[tauri::command]
async fn set_openai_compatible_api_key(
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    value: String,
    activation: Option<Activation>,
) -> UiResult<()> {
    let value = Secret::new(value);
    pressed(&guard, "set_openai_compatible_api_key", activation.as_ref())?;
    let client = host.client();
    desk::set_openai_compatible_api_key(client.as_ref(), value).await
}

/// `Remove` a model API key.
#[tauri::command]
async fn remove_model_api_key(
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    name: String,
    activation: Option<Activation>,
) -> UiResult<()> {
    pressed(&guard, "remove_model_api_key", activation.as_ref())?;
    let client = host.client();
    desk::remove_model_api_key(client.as_ref(), &name).await
}

/// `Copy` of a set-up text that holds a token: kept out of clipboard
/// history and cloud clipboard, cleared after 60 s if unchanged.
#[tauri::command]
async fn copy_secret_text(
    guard: State<'_, ActivationGuard>,
    text: String,
    activation: Option<Activation>,
) -> UiResult<()> {
    let text = zeroize::Zeroizing::new(text);
    pressed(&guard, "copy_secret_text", activation.as_ref())?;
    let sequence = crate::clipboard::copy_excluded(&text).map_err(|_| UiError {
        code: "cannot_copy".into(),
        message: "Refab could not copy that. Select the text and copy it.".into(),
    })?;
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(crate::clipboard::CLEAR_AFTER).await;
        crate::clipboard::clear_if_unchanged(sequence);
    });
    Ok(())
}

/// `Add to Claude Desktop` (W-07): the save dialog, then the extension
/// (no token in it) and its grant. `None` when the person cancels: nothing
/// is written and no grant is made.
#[tauri::command]
async fn add_to_claude_desktop(
    app: AppHandle,
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    name: String,
    scopes: Vec<String>,
    printers: Option<Vec<String>>,
    activation: Option<Activation>,
) -> UiResult<Option<AddedToClaudeDesktop>> {
    pressed(&guard, "add_to_claude_desktop", activation.as_ref())?;
    let filter = ("Claude Desktop extension", &["mcpb"][..]);
    let Some(dest) = choose_file(&app, filter, Some(extension::FILE_NAME.into())).await else {
        return Ok(None);
    };
    let client = host.client();
    let info = desk::install_info(&host);
    extension::add_to_claude_desktop(
        client.as_ref(),
        &info,
        &dest,
        &name,
        &scopes,
        printers.as_deref(),
    )
    .await
    .map(Some)
}

// --- The scan engine (P1-26, Settings › Scanning) ----------------------------

/// What the build offers, what is installed and the progress (a read).
#[tauri::command]
async fn scan_engine(engine: State<'_, Arc<ScanEngine>>) -> UiResult<EngineStatus> {
    Ok(engine.status())
}

/// `Add the scan engine`: from this version's release, in the background;
/// the window reads `scan_engine` for its progress.
#[tauri::command]
async fn add_scan_engine(
    host: State<'_, Host>,
    engine: State<'_, Arc<ScanEngine>>,
    guard: State<'_, ActivationGuard>,
    activation: Option<Activation>,
) -> UiResult<EngineStatus> {
    pressed(&guard, "add_scan_engine", activation.as_ref())?;
    Ok(engine.start(Action::Add, host.client())?)
}

/// `Update the scan engine`: this build's pack in place of the one there.
#[tauri::command]
async fn update_scan_engine(
    host: State<'_, Host>,
    engine: State<'_, Arc<ScanEngine>>,
    guard: State<'_, ActivationGuard>,
    activation: Option<Activation>,
) -> UiResult<EngineStatus> {
    pressed(&guard, "update_scan_engine", activation.as_ref())?;
    Ok(engine.start(Action::Update, host.client())?)
}

/// `Remove the scan engine` (after the window asked first).
#[tauri::command]
async fn remove_scan_engine(
    host: State<'_, Host>,
    engine: State<'_, Arc<ScanEngine>>,
    guard: State<'_, ActivationGuard>,
    activation: Option<Activation>,
) -> UiResult<EngineStatus> {
    pressed(&guard, "remove_scan_engine", activation.as_ref())?;
    Ok(engine.start(Action::Remove, host.client())?)
}

// --- The firewall (G-03, ADR-0048) ---------------------------------------------

/// `Fix` in Home > This PC: Refab's firewall rules added through Windows'
/// administrator prompt. Its own press first.
#[tauri::command]
async fn fix_firewall(
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    activation: Option<Activation>,
) -> UiResult<crate::firewall::FirewallView> {
    pressed(&guard, "fix_firewall", activation.as_ref())?;
    commands::fix_firewall(&host).await
}

// --- Reach from anywhere (R-03, ADR-0055) -------------------------------------

/// **Reach from anywhere** on or off: the firewall rule with one
/// administrator prompt, then the server. Its own press first.
#[tauri::command]
async fn set_remote_link(
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    enabled: bool,
    activation: Option<Activation>,
) -> UiResult<crate::remote_link::SwitchAnswer> {
    pressed(&guard, "set_remote_link", activation.as_ref())?;
    commands::set_remote_link(&host, enabled).await
}

/// A phone's **Remote access** on or off. Its own press first.
#[tauri::command]
async fn set_phone_remote(
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    phone_id: String,
    on: bool,
    activation: Option<Activation>,
) -> UiResult<()> {
    pressed(&guard, "set_phone_remote", activation.as_ref())?;
    commands::set_phone_remote(&host, &phone_id, on).await
}

/// **Disconnect** a phone connected remotely now. Its own press first.
#[tauri::command]
async fn disconnect_remote_phone(
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    phone_id: String,
    activation: Option<Activation>,
) -> UiResult<()> {
    pressed(&guard, "disconnect_remote_phone", activation.as_ref())?;
    commands::disconnect_remote_phone(&host, &phone_id).await
}

// --- Phones & agents › Claude on this PC (W-08) ------------------------------

/// The switch and the Claude apps found (a read; no token, no secret).
#[tauri::command]
async fn claude_on_this_pc(host: State<'_, Host>) -> UiResult<crate::claude::ClaudeStatus> {
    Ok(commands::claude_on_this_pc(&host))
}

/// `Let Claude on this PC use Refab`: the person's own switch. Its press
/// first; then the local grant and Refab's entries in Claude's files.
#[tauri::command]
async fn set_claude_on_this_pc(
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    on: bool,
    activation: Option<Activation>,
) -> UiResult<crate::claude::ClaudeStatus> {
    pressed(&guard, "set_claude_on_this_pc", activation.as_ref())?;
    commands::set_claude_on_this_pc(&host, on).await
}

// --- Settings › Slicer (G-01) -------------------------------------------------

/// `Choose…`: Windows' open dialog for a program, then the picked path to
/// `PUT /v1/slicer`, which checks it is OrcaSlicer or PrusaSlicer. `None`
/// when the person cancels the dialog: nothing is sent.
#[tauri::command]
async fn choose_slicer(
    app: AppHandle,
    host: State<'_, Host>,
    guard: State<'_, ActivationGuard>,
    activation: Option<Activation>,
) -> UiResult<Option<WindowAnswer>> {
    pressed(&guard, "choose_slicer", activation.as_ref())?;
    let Some(program) = choose_file(&app, slicer::PROGRAMS, None).await else {
        return Ok(None);
    };
    let client = host.client();
    slicer::choose(client.as_ref(), &program).await.map(Some)
}
