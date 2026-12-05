//! Claude on this PC (ADR-0057, W-08; `desktop-app.md`, "Claude on this
//! PC"): Claude Code and Claude Desktop use Refab with nothing to set up.
//!
//! - **The installer's checkbox** writes `on` or `off` to
//!   [`CHOICE_FILE`] in the install folder. The tray reads it once at start
//!   ([`take_installer_choice`]), keeps it in `tray.json` as pending and
//!   deletes the file; it is applied once the server is ready ([`sync`]).
//! - **The switch** in Phones & agents ([`set`]) is the person's own press.
//! - On: the server makes the local grant (`POST /v1/grants/local`), then
//!   Refab's entry is merged into each Claude app's settings file
//!   ([`crate::claude_config`]). Off: `DELETE /v1/grants/local`, then the
//!   entries are removed. At every start while on and the grant exists, the
//!   entries are merged again (a Claude app installed later is picked up).
//!
//! Only a person turns it on or off; no tool, card or window route reaches
//! it (CLAUDE.md rule 6). The tray never sees the grant's token: the server
//! keeps it with DPAPI and only `refab-api mcp --local-grant` reads it.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::Serialize;

use crate::claude_config::{self, App, Change, Entry};
use crate::commands::{UiError, UiResult};
use crate::host::Host;
use crate::http::TrayClient;

/// The installer's choice, in the install folder: `on` or `off`.
pub const CHOICE_FILE: &str = "claude-on-this-pc.choice";
/// The command-line flag the uninstaller runs the tray with.
pub const REMOVE_FLAG: &str = "--remove-claude-entries";

/// Where the Claude apps keep their settings, from the environment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClaudeHome {
    /// `%USERPROFILE%`: Claude Code's `.claude.json` and `.claude\`.
    pub user_profile: Option<PathBuf>,
    /// `%APPDATA%`: Claude Desktop's `Claude\`.
    pub app_data: Option<PathBuf>,
    /// `%LOCALAPPDATA%`: the Store build's `Packages\Claude_*\`, and the
    /// default data folder.
    pub local_app_data: Option<PathBuf>,
}

impl ClaudeHome {
    /// From this process's environment.
    pub fn from_env() -> Self {
        let var = |name| {
            std::env::var_os(name)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        ClaudeHome {
            user_profile: var("USERPROFILE"),
            app_data: var("APPDATA"),
            local_app_data: var("LOCALAPPDATA"),
        }
    }

    /// Every settings file of an installed Claude app, and the apps not
    /// found (`None`).
    pub fn targets(&self) -> Vec<(App, Option<PathBuf>)> {
        let mut out = Vec::new();
        // Claude Code: its file, or its folder, says it is installed.
        let code = self.user_profile.as_ref().and_then(|home| {
            let file = home.join(".claude.json");
            (file.is_file() || home.join(".claude").is_dir()).then_some(file)
        });
        out.push((App::ClaudeCode, code));
        // Claude Desktop: `%APPDATA%\Claude`, and the Store build's copy.
        let mut desktop = Vec::new();
        if let Some(dir) = self.app_data.as_ref().map(|d| d.join("Claude"))
            && dir.is_dir()
        {
            desktop.push(dir.join("claude_desktop_config.json"));
        }
        if let Some(packages) = self.local_app_data.as_ref().map(|d| d.join("Packages"))
            && let Ok(entries) = std::fs::read_dir(&packages)
        {
            let mut found: Vec<PathBuf> = entries
                .filter_map(Result::ok)
                .filter(|e| e.file_name().to_string_lossy().starts_with("Claude_"))
                .map(|e| e.path().join("LocalCache").join("Roaming").join("Claude"))
                .filter(|d| d.is_dir())
                .map(|d| d.join("claude_desktop_config.json"))
                .collect();
            found.sort();
            desktop.extend(found);
        }
        if desktop.is_empty() {
            out.push((App::ClaudeDesktop, None));
        }
        out.extend(desktop.into_iter().map(|p| (App::ClaudeDesktop, Some(p))));
        out
    }
}

/// One Claude app's line in Phones & agents.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AppStatus {
    /// `claude_code` or `claude_desktop`.
    pub app: App,
    /// The settings file (absent when the app was not found).
    pub file: Option<String>,
    /// `connected`, `not_found`, `unparsable`, `taken`, `failed` or `off`.
    pub outcome: &'static str,
    /// For `failed`: why (never a secret).
    pub reason: Option<String>,
}

/// What `claude_on_this_pc` answers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ClaudeStatus {
    /// The switch.
    pub on: bool,
    /// The local grant, while there is one.
    pub agent_id: Option<String>,
    /// Each Claude app found or not, as last registered or removed.
    pub apps: Vec<AppStatus>,
    /// Whether this start's sync with Claude's settings files has run;
    /// until then `on` and `apps` are not known yet.
    pub synced: bool,
}

/// The status, kept by the host.
#[derive(Debug, Default)]
pub struct ClaudeState {
    status: Mutex<ClaudeStatus>,
    /// One change at a time (the switch, the start-up sync).
    busy: tokio::sync::Mutex<()>,
}

impl ClaudeState {
    fn set(&self, change: impl FnOnce(&mut ClaudeStatus)) {
        change(&mut self.status.lock().unwrap_or_else(|e| e.into_inner()));
    }

    /// The status now.
    pub fn get(&self) -> ClaudeStatus {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

/// Read the installer's choice from `install_dir`, keep it as pending in
/// the tray's settings, and delete the file. Anything but `on` or `off` is
/// ignored (and deleted).
pub fn take_installer_choice(install_dir: &Path, settings: &crate::settings::SettingsStore) {
    let path = install_dir.join(CHOICE_FILE);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    let choice = match text.trim() {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    };
    if let Some(on) = choice {
        if let Err(e) = settings.update(|s| s.claude_pending = Some(on)) {
            tracing::warn!(error = %e, "cannot keep the installer's Claude on this PC choice");
            return;
        }
        tracing::info!(
            on,
            "the installer's Claude on this PC choice will be applied"
        );
    }
    if let Err(e) = std::fs::remove_file(&path) {
        tracing::warn!(error = %e.kind(), "cannot delete the installer's choice file");
    }
}

/// The entry for this install: the server program, and the environment
/// the launcher needs to find this install's port and data folder.
pub fn entry_for(host: &Host) -> Entry {
    let config = &host.inner.config;
    let mut env = Vec::new();
    // The port the running server's loopback listener has.
    let port = host
        .inner
        .supervisor
        .session()
        .map_or(config.listen_addr.port(), |s| s.ready.loopback.port());
    if port != 47100 {
        env.push(("REFAB_LISTEN_ADDR".to_owned(), format!("127.0.0.1:{port}")));
    }
    let default_data = config
        .claude_home
        .local_app_data
        .as_ref()
        .map(|d| d.join(crate::data_folder::DATA_FOLDER));
    if default_data.as_deref() != Some(config.data_dir.as_path()) {
        env.push((
            "REFAB_DATA_DIR".to_owned(),
            config.data_dir.to_string_lossy().into_owned(),
        ));
    }
    Entry {
        exe: config.server_program.to_string_lossy().into_owned(),
        env,
    }
}

fn line(app: App, file: Option<&Path>, change: Option<&Change>) -> AppStatus {
    let (outcome, reason) = match change {
        None => ("not_found", None),
        Some(Change::Connected | Change::AlreadyConnected) => ("connected", None),
        Some(Change::Removed | Change::NotThere) => ("off", None),
        Some(Change::Unparsable) => ("unparsable", None),
        Some(Change::Taken) => ("taken", None),
        Some(Change::Failed(r)) => ("failed", Some(r.clone())),
    };
    AppStatus {
        app,
        file: file.map(|f| f.to_string_lossy().into_owned()),
        outcome,
        reason,
    }
}

/// Merge Refab's entry into every Claude app found.
pub fn register_all(home: &ClaudeHome, entry: &Entry) -> Vec<AppStatus> {
    home.targets()
        .into_iter()
        .map(|(app, file)| {
            let change = file
                .as_deref()
                .map(|f| claude_config::register(f, app, entry));
            if let Some(c) = &change {
                tracing::info!(?app, outcome = ?c, "Claude on this PC: registered");
            }
            line(app, file.as_deref(), change.as_ref())
        })
        .collect()
}

/// Remove Refab's own entry from every Claude app's file; nothing else.
pub fn unregister_all(home: &ClaudeHome, exe: Option<&str>) -> Vec<AppStatus> {
    home.targets()
        .into_iter()
        .map(|(app, file)| {
            let change = file.as_deref().map(|f| claude_config::unregister(f, exe));
            if let Some(c) = &change {
                tracing::info!(?app, outcome = ?c, "Claude on this PC: entry removed");
            }
            line(app, file.as_deref(), change.as_ref())
        })
        .collect()
}

/// `refab-bridge.exe --remove-claude-entries`, run by the uninstaller:
/// Refab's own entries removed from both apps' files, nothing else.
pub fn remove_entries_from_env() {
    // This program's own server, beside it.
    let exe = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("refab-api.exe")))
        .map(|p| p.to_string_lossy().into_owned());
    for status in unregister_all(&ClaudeHome::from_env(), exe.as_deref()) {
        if let Some(file) = status.file {
            eprintln!("{file}: {}", status.outcome);
        }
    }
}

fn server_exe(host: &Host) -> String {
    host.inner
        .config
        .server_program
        .to_string_lossy()
        .into_owned()
}

fn save(host: &Host, change: impl FnOnce(&mut crate::settings::TraySettings)) {
    if let Err(e) = host.inner.settings.update(change) {
        tracing::warn!(error = %e, "cannot save the Claude on this PC setting");
    }
}

fn after_register(host: &Host, agent_id: String, apps: Vec<AppStatus>) {
    let any = apps.iter().any(|a| a.outcome == "connected");
    save(host, |s| {
        s.claude_on_this_pc = true;
        s.claude_registered = s.claude_registered || any;
    });
    host.inner.claude.set(|st| {
        st.on = true;
        st.agent_id = Some(agent_id);
        st.apps = apps;
    });
}

fn after_unregister(host: &Host, apps: Vec<AppStatus>) {
    let left = apps.iter().any(|a| a.outcome == "connected");
    save(host, |s| {
        s.claude_on_this_pc = false;
        s.claude_registered = left;
    });
    host.inner.claude.set(|st| {
        st.on = false;
        st.agent_id = None;
        st.apps = apps;
    });
}

async fn apply(host: &Host, client: &TrayClient, on: bool) -> UiResult<()> {
    let home = host.inner.config.claude_home.clone();
    if on {
        let grant = client.create_local_grant().await?;
        tracing::info!(agent_id = %grant.agent_id, "Claude on this PC turned on");
        let apps = register_all(&home, &entry_for(host));
        after_register(host, grant.agent_id, apps);
    } else {
        client.delete_local_grant().await?;
        tracing::info!("Claude on this PC turned off");
        after_unregister(host, unregister_all(&home, Some(&server_exe(host))));
    }
    Ok(())
}

/// The switch `Let Claude on this PC use Refab` (a person's press, checked
/// by the shell before this runs).
pub async fn set(host: &Host, on: bool) -> UiResult<ClaudeStatus> {
    let client = host.client().ok_or_else(|| {
        UiError::new(
            "server_down",
            "The Refab server is not running right now; it is being restarted.",
        )
    })?;
    let _one = host.inner.claude.busy.lock().await;
    apply(host, &client, on).await?;
    save(host, |s| s.claude_pending = None);
    Ok(host.inner.claude.get())
}

/// After `Revoke` on the local grant in the grants list: Claude on this PC
/// is off, and Refab's entries go.
pub async fn after_local_revoked(host: &Host) {
    let _one = host.inner.claude.busy.lock().await;
    let home = host.inner.config.claude_home.clone();
    after_unregister(host, unregister_all(&home, Some(&server_exe(host))));
}

/// At every server start: apply the installer's pending choice, then keep
/// the files as the setting says (merge while on and the grant exists;
/// remove Refab's entries while off, if it ever wrote them). Then the
/// status is `synced`: the window says "checking" until then, not the
/// default "off" (the first run's welcome screen opened before this ran and
/// said Claude was off while it was being connected).
pub async fn sync(host: &Host) {
    let Some(client) = host.client() else {
        return;
    };
    sync_with(host, &client).await;
    host.inner.claude.set(|st| st.synced = true);
}

async fn sync_with(host: &Host, client: &TrayClient) {
    let _one = host.inner.claude.busy.lock().await;
    let settings = host.inner.settings.get();
    if let Some(on) = settings.claude_pending {
        match apply(host, client, on).await {
            Ok(()) => save(host, |s| s.claude_pending = None),
            Err(e) => {
                tracing::warn!(code = %e.code, "the installer's Claude on this PC choice waits for the next start");
            }
        }
        return;
    }
    let home = host.inner.config.claude_home.clone();
    if settings.claude_on_this_pc {
        match client.local_grant().await {
            Ok(Some(grant)) => {
                let apps = register_all(&home, &entry_for(host));
                after_register(host, grant.agent_id, apps);
            }
            // Revoked or gone (a restored back-up): off.
            Ok(None) => after_unregister(host, unregister_all(&home, Some(&server_exe(host)))),
            Err(e) => tracing::warn!(code = %e.code, "cannot read Claude on this PC's grant"),
        }
    } else if settings.claude_registered {
        after_unregister(host, unregister_all(&home, Some(&server_exe(host))));
    } else {
        // Nothing to touch; show which apps are there.
        let apps = home
            .targets()
            .into_iter()
            .map(|(app, file)| AppStatus {
                outcome: if file.is_some() { "off" } else { "not_found" },
                ..line(app, file.as_deref(), None)
            })
            .collect();
        host.inner.claude.set(|st| {
            st.on = false;
            st.agent_id = None;
            st.apps = apps;
        });
    }
}

/// `claude_on_this_pc` (a read).
pub fn status(host: &Host) -> ClaudeStatus {
    host.inner.claude.get()
}
