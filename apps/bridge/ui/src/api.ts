// The window's only way to act: the app's own Tauri commands
// (apps/bridge/src-tauri/src/shell, listed in src/window/command_list.rs).
// The window never talks to the server, a printer or the internet itself
// (ADR-0019, ADR-0035): the server's routes go through the `api` command,
// which adds the tray credential in Rust. The credential never comes here.
//
// Every command that acts carries the press of its own control (press.ts);
// without one it is refused here, and again in Rust.
//
// Secrets typed here (a printer access code, the model API key) are passed
// to their command and nowhere else: nothing in this window logs, stores or
// shows them again. There is no console output anywhere in src/.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { PhoneLinkFields } from "@refab/client";
import { NOT_ACTIVATED, takePress } from "./press";

export type ServerState =
  | { state: "starting" }
  | { state: "running"; loopback: string; lan: string | null }
  | { state: "restarting"; attempt: number; retry_in_ms: number; reason: string }
  | { state: "stopping" }
  | { state: "stopped" }
  | { state: "failed"; reason: string };

export type ServerStatus = ServerState & {
  waiting_for_prints: string | null;
  starts: number;
};

export interface BridgeStatus {
  paired: boolean;
  link: string;
  message: string | null;
}

export interface PhoneAccess {
  on: boolean;
  address: string | null;
  choices: string[];
}

/** A firewall rule's state, or a group's (ADR-0048). */
export type FirewallRuleState = "in_place" | "missing" | "wrong" | "unchecked";

/** Refab's Windows Firewall rules (ADR-0048): Home › This PC and the pairing panel. */
export interface FirewallView {
  /** Read at least once. */
  checked: boolean;
  /** The server's rule that lets paired phones in (Private networks only). */
  phones: FirewallRuleState;
  /** The rules that keep the workers off the network. */
  workers: FirewallRuleState;
  /** The remote link's rule (W-09: added by the installer). Absent from an older tray. */
  remote?: FirewallRuleState;
  /** `Fix` can run on this PC (Windows). */
  can_fix: boolean;
  /** Windows' administrator prompt is up. */
  fixing: boolean;
  /** What the last `Fix` did, in words. */
  message: string | null;
  rules: { name: string; group: "workers" | "phones" | "remote"; state: FirewallRuleState; problem: string | null }[];
}

export interface TrayStatus {
  server: ServerStatus;
  bridge: BridgeStatus;
  phone_access: PhoneAccess;
  /** Absent from an older tray. */
  firewall?: FirewallView;
  printing: boolean;
  update_waiting: string | null;
  /** The app's version (`0.1.0`). */
  version?: string;
  /** The welcome screen shows (W-09): the first run is not done. Absent from an older tray. */
  first_run?: boolean;
}

export interface PrinterRow {
  printer_id: string;
  name: string;
  state: { kind?: string } | null;
  job_id: string | null;
  allow_auto_approve: boolean;
  auto_approve_available: boolean;
}

export interface StopResult {
  accepted: boolean;
  detail: string;
}

export interface QrView {
  svg: string;
  expires_at: string;
  address: string | null;
}

export interface PhoneAccessChange {
  restarting_now: boolean;
  message: string;
}

/** A paired phone, with the remote link's fields (remote-link.md; absent from an older server). */
export interface Phone extends PhoneLinkFields {
  phone_id: string;
  name: string;
  paired_at: string;
  last_seen: string | null;
}

/**
 * What `set_remote_link` answers: the server's answer to
 * `POST /v1/remote-link` (read by the shared client like any route's) and,
 * when there is one, a line about the firewall rule.
 */
export interface RemoteSwitchAnswer extends WindowAnswer {
  note: string | null;
}

export interface Grant {
  agent_id: string;
  name: string;
  scopes: string[];
  printers: string[] | null;
  revoked: boolean;
  suspended: boolean;
  kind: string;
}

/** One Claude app's line in Claude on this PC (W-08). */
export interface ClaudeAppStatus {
  app: "claude_code" | "claude_desktop";
  /** Its settings file; absent when the app was not found. */
  file: string | null;
  outcome: "connected" | "not_found" | "unparsable" | "taken" | "failed" | "off";
  /** For `failed`: why (never a secret). */
  reason: string | null;
}

/** What `claude_on_this_pc` and `set_claude_on_this_pc` answer (no token). */
export interface ClaudeStatus {
  on: boolean;
  /** The local grant, while there is one. */
  agent_id: string | null;
  apps: ClaudeAppStatus[];
  /** Whether the start-up sync with Claude's settings files has run; until then `on` and `apps` are not known (say "checking", not "off"). */
  synced: boolean;
}

export interface GrantWithToken {
  grant: Grant;
  token: string;
}

/** `Add to Claude Desktop` (W-07): the new grant, its token (shown once) and the saved file's name. */
export interface AddedToClaudeDesktop extends GrantWithToken {
  file: string;
}

export interface WindowSettings {
  keep_running_when_closed: boolean;
}

/** The question before Refab quits (lifecycle.rs). */
export interface QuitQuestion {
  printers: string[];
  title: string;
  body: string;
}

/** A release `latest.json` announced (releases.md, "Updates"). */
export interface UpdateRelease {
  version: string;
  notes: string;
  pub_date: string | null;
}

/** What the updater is doing (src-tauri/src/updater). */
export type UpdateState =
  | { state: "not_set_up" }
  | { state: "not_checked" }
  | { state: "checking" }
  | { state: "up_to_date" }
  | { state: "available"; release: UpdateRelease }
  | { state: "waiting_for_idle"; release: UpdateRelease; reason: string | null }
  | { state: "downloading"; release: UpdateRelease }
  | { state: "installing"; release: UpdateRelease }
  | { state: "could_not_check"; message: string }
  | { state: "not_installed"; message: string };

export type UpdateStatus = UpdateState & {
  /** This app's version. */
  version: string;
  /** `Check for updates daily`. */
  check_daily: boolean;
  /** When the last check finished, Unix ms. */
  last_checked_ms: number | null;
};

/** One request to the server, through Rust: no address, no header. */
export interface WindowRequest {
  method: "GET" | "POST" | "PATCH" | "DELETE" | "PUT";
  path: string;
  body?: string;
}

export interface WindowAnswer {
  status: number;
  body: string;
}

/** An error from a tray command. Never holds a secret. */
export interface UiError {
  code: string;
  message: string;
}

/** What `export_project` wrote. */
export interface ExportedProject {
  bytes: number;
  file_name: string;
}

export interface TrayNotification {
  title: string;
  body: string;
}

/** This install (`install_info`): no secret. */
export interface InstallInfo {
  /** The full path of `refab-api.exe`. */
  exe: string;
  /** The loopback listener's port. */
  port: number;
  data_dir: string;
  version: string;
}

/** The install's THIRD-PARTY-NOTICES.txt (`third_party_notices`; Settings › About). */
export interface Notices {
  text: string;
}

/** A job as `Print a file` and `Print again` answer it (jobs-api.md, "Job"). */
export interface DeskJob {
  job_id: string;
  printer_id: string | null;
  file_id: string;
  name: string;
  state: string;
  reason?: string | null;
}

/** The Activity page's filters, as `export_activity` takes them. */
export interface ActivityFilter {
  actor?: string;
  printer_id?: string;
  since?: string;
  until?: string;
}

/** What a restore staged (jobs-api.md, "Back-up and restore"). */
export interface StagedRestore {
  created_at: string;
  app_version: string;
  files: number;
  bytes: number;
}

/** The scan engine as `scan_engine` reports it (src-tauri/src/engine_pack). */
export interface EngineStatus {
  /** This build has the built-in values, so it offers a download. */
  offered: boolean;
  file: string | null;
  /** The download's size in bytes. */
  size: number | null;
  installed: { version: string; from_this_build: boolean } | null;
  update_offered: boolean;
  working: { action: "add" | "update" | "remove"; step: "downloading" | "checking" | "moving"; done: number; total: number } | null;
  last: { ok: boolean; message: string } | null;
}

/** The model keys Settings › Assistant may remove. */
export type ModelKeyName = "model-api-key" | "openai-compatible-api-key";

export interface TrayApi {
  status(): Promise<TrayStatus>;
  printers(): Promise<PrinterRow[]>;
  setAccessCode(printerId: string, code: string): Promise<void>;
  /**
   * Add a network printer with the API key from the window's own secret
   * field: `request` is the add's JSON body without a key; Rust puts the key
   * in and sends it once. The answer never holds the key (ADR-0045).
   */
  addNetworkPrinter(request: string, key: string): Promise<WindowAnswer>;
  setAllowAutoApprove(printerId: string, on: boolean): Promise<boolean>;
  stopPrinter(printerId: string): Promise<StopResult>;
  /**
   * A new pairing code (a read). `remote` is the welcome screen's tick `Also
   * let this phone reach Refab away from home` (W-09): kept by the server
   * with the code, never in it.
   */
  pairingQr(remote?: boolean): Promise<QrView>;
  /** The welcome screen's `Done` (W-09; a press): the window opens on Home from then on. */
  finishFirstRun(): Promise<void>;
  enablePhoneAccess(ip: string): Promise<PhoneAccessChange>;
  phones(): Promise<Phone[]>;
  removePhone(phoneId: string): Promise<void>;
  renamePhone(phoneId: string, name: string): Promise<void>;
  grants(): Promise<Grant[]>;
  createGrant(name: string, scopes: string[], printers: string[] | null): Promise<GrantWithToken>;
  rotateGrantToken(agentId: string): Promise<string>;
  revokeGrant(agentId: string): Promise<Grant>;
  setModelApiKey(value: string): Promise<void>;
  /** The kill switch: `POST /v1/kill-switch` through `api`. */
  killSwitch(): Promise<void>;
  logs(lines: number): Promise<string[]>;
  pairBridge(): Promise<BridgeStatus>;
  autostartEnabled(): Promise<boolean>;
  setAutostart(on: boolean): Promise<boolean>;
  windowSettings(): Promise<WindowSettings>;
  setKeepRunning(on: boolean): Promise<WindowSettings>;
  /** `Quit anyway`: stops the server and the bridge, then exits. */
  quitApp(): Promise<void>;
  /** The updater's state. */
  updateStatus(): Promise<UpdateStatus>;
  /** `Check now`: reads the latest release; never downloads or installs. */
  checkForUpdates(): Promise<UpdateStatus>;
  /** `Check for updates daily`. */
  setUpdateCheckDaily(on: boolean): Promise<UpdateStatus>;
  /** `Install`: refused while a printer is in use. */
  installUpdate(): Promise<UpdateStatus>;
  /** `Install when idle`: waits until no printer is in use, then installs once. */
  installUpdateWhenIdle(): Promise<UpdateStatus>;
  /** `Don't wait`. */
  cancelUpdateWait(): Promise<UpdateStatus>;
  /** A server route through Rust; a route that acts takes the pending press. */
  api(request: WindowRequest): Promise<WindowAnswer>;
  /** A project file's bytes (the 3D view, photos): a read. */
  projectFile(fileId: string): Promise<ArrayBuffer>;
  /** `Export…`: the save dialog, then the export; `null` when cancelled. */
  exportProject(projectId: string, name: string): Promise<ExportedProject | null>;
  /** `Import…`: the open dialog, then the server's answer; `null` when cancelled. */
  importProject(): Promise<WindowAnswer | null>;
  /** `Show in folder`: Explorer with the file selected (the path is Rust's, from the manifest). */
  showInFolder(projectId: string, fileId: string): Promise<void>;
  /** This install's folder, version, server path and port (a read; no secret). */
  installInfo(): Promise<InstallInfo>;
  /** The install's THIRD-PARTY-NOTICES.txt (a read; no argument): `not_found` in a build without it. */
  thirdPartyNotices(): Promise<Notices>;
  /** `Print a file`: the open dialog, upload, create the job, ask for approval (never approves); `null` when cancelled. */
  printFile(printerId: string): Promise<DeskJob | null>;
  /** `Print again`: the same file and printer; asks for approval, never approves. */
  printAgain(jobId: string): Promise<DeskJob>;
  /** `Export CSV…`: how many entries were written; `null` when cancelled. */
  exportActivity(filter: ActivityFilter): Promise<number | null>;
  /** `Back up now`: the archive's size; `null` when cancelled. */
  backUp(): Promise<number | null>;
  /** `Restore…`: what was staged (the server then restarts); `null` when cancelled. */
  restoreBackup(): Promise<StagedRestore | null>;
  /** `Open folder`: the data folder in Explorer. */
  openDataFolder(): Promise<void>;
  /** `Restart server`: refused while a printer is active. */
  restartServer(): Promise<void>;
  /** `Save support bundle…`: `null` when cancelled. */
  saveSupportBundle(): Promise<null | void>;
  /**
   * Settings › About's `Save diagnostics…` (M4-01): Rust's save dialog, then
   * the server's redacted diagnostics written there; `null` when cancelled.
   * Nothing is sent anywhere but the server on this PC.
   */
  saveDiagnostics(): Promise<null | void>;
  /** The OpenAI-compatible key, saved by Rust for the saved address's origin. */
  setOpenAiCompatibleApiKey(value: string): Promise<void>;
  /** `Remove` a model key. */
  removeModelApiKey(name: ModelKeyName): Promise<void>;
  /** `Copy` of text holding a token: out of clipboard history, cleared after 60 s. */
  copySecretText(text: string): Promise<void>;
  /**
   * `Add to Claude Desktop` (W-07): Rust's save dialog, a `.mcpb` file that
   * holds no token, then the grant. `null` when the person cancels.
   */
  addToClaudeDesktop(name: string, scopes: string[], printers: string[] | null): Promise<AddedToClaudeDesktop | null>;
  /** The scan engine (P1-26): what this build offers, what is installed, the progress (a read). */
  scanEngine(): Promise<EngineStatus>;
  /** `Add the scan engine`: starts the download from this version's release. */
  addScanEngine(): Promise<EngineStatus>;
  /** `Update the scan engine`: this build's pack in place of the one there. */
  updateScanEngine(): Promise<EngineStatus>;
  /** `Remove the scan engine`. */
  removeScanEngine(): Promise<EngineStatus>;
  /** `Fix` (Home › This PC): Refab's firewall rules through Windows' administrator prompt. */
  fixFirewall(): Promise<FirewallView>;
  /**
   * Phones & agents' **Reach from anywhere** (ADR-0055): on, the firewall
   * rule through one administrator prompt, then `POST /v1/remote-link`; off,
   * the POST, then the rule removed. A declined prompt is refused
   * (`firewall_declined`) and nothing is sent. Tray only, a person's click.
   */
  setRemoteLink(enabled: boolean): Promise<RemoteSwitchAnswer>;
  /** A phone's **Remote access** (`PATCH /v1/phones/{id}` `{remote}` from Rust). */
  setPhoneRemote(phoneId: string, on: boolean): Promise<void>;
  /** **Disconnect** a phone connected remotely now (from Rust). */
  disconnectRemotePhone(phoneId: string): Promise<void>;
  /** Claude on this PC (W-08; ADR-0057): the switch and the Claude apps found (a read). */
  claudeOnThisPc(): Promise<ClaudeStatus>;
  /**
   * **Let Claude on this PC use Refab** (a person's click; tray only): on,
   * the local grant and Refab's entry in Claude's settings files; off, both
   * gone. Never reachable from the chat or a tool.
   */
  setClaudeOnThisPc(on: boolean): Promise<ClaudeStatus>;
  /**
   * Settings › Slicer's `Choose…` (G-01): Rust's open dialog for a program,
   * then `PUT /v1/slicer` with its path; the server's answer, or `null` when
   * the person cancels. The window never names a path.
   */
  chooseSlicer(): Promise<WindowAnswer | null>;
  /** Notifications the tray showed; returns the unsubscribe function. */
  onNotification(handler: (n: TrayNotification) => void): Promise<() => void>;
  /** The quit question (from the tray menu or the close button). */
  onConfirmQuit(handler: (q: QuitQuestion) => void): Promise<() => void>;
}

/** What to tell the person about a failed command. */
export function errorMessage(e: unknown): string {
  if (e && typeof e === "object" && "message" in e && typeof e.message === "string") {
    return e.message;
  }
  if (typeof e === "string") return e;
  return "Something went wrong.";
}

/** The error's stable code, if it has one. */
export function errorCode(e: unknown): string | null {
  if (e && typeof e === "object" && "code" in e && typeof e.code === "string") {
    return e.code;
  }
  return null;
}

/**
 * The commands that act (each needs the press of its own control). The
 * `api` command needs it for every route but a read.
 */
export const PRESS_COMMANDS = [
  "stop_printer",
  "set_access_code",
  "add_network_printer",
  "set_allow_auto_approve",
  "enable_phone_access",
  "remove_phone",
  "rename_phone",
  "create_grant",
  "rotate_grant_token",
  "revoke_grant",
  "set_model_api_key",
  "pair_bridge",
  "set_autostart",
  "set_keep_running",
  "quit_app",
  "export_project",
  "import_project",
  "show_in_folder",
  "check_for_updates",
  "set_update_check_daily",
  "install_update",
  "install_update_when_idle",
  "cancel_update_wait",
  "print_file",
  "print_again",
  "export_activity",
  "back_up",
  "restore_backup",
  "open_data_folder",
  "restart_server",
  "save_support_bundle",
  "set_openai_compatible_api_key",
  "remove_model_api_key",
  "copy_secret_text",
  "add_to_claude_desktop",
  "add_scan_engine",
  "update_scan_engine",
  "remove_scan_engine",
  "fix_firewall",
  "choose_slicer",
  "save_diagnostics",
  "set_remote_link",
  "set_phone_remote",
  "disconnect_remote_phone",
  "set_claude_on_this_pc",
  "finish_first_run",
] as const;

type PressCommand = (typeof PRESS_COMMANDS)[number];

/** A command that acts, with the pending press; refused here without one. */
function acting<T>(command: PressCommand, args: Record<string, unknown> = {}): Promise<T> {
  const activation = takePress();
  if (!activation || !activation.trusted) return Promise.reject({ ...NOT_ACTIVATED });
  return invoke<T>(command, { ...args, activation });
}

/** A server route through Rust; anything but a read takes the pending press. */
function viaApi(request: WindowRequest): Promise<WindowAnswer> {
  if (request.method === "GET") return invoke<WindowAnswer>("api", { request });
  const activation = takePress();
  if (!activation || !activation.trusted) return Promise.reject({ ...NOT_ACTIVATED });
  return invoke<WindowAnswer>("api", { request, activation });
}

/** The real commands, over Tauri's IPC. Argument names are camelCase. */
export const tauriApi: TrayApi = {
  status: () => invoke("status"),
  printers: () => invoke("printers"),
  setAccessCode: (printerId, code) => acting("set_access_code", { printerId, code }),
  addNetworkPrinter: (request, key) => acting("add_network_printer", { request, key }),
  setAllowAutoApprove: (printerId, on) => acting("set_allow_auto_approve", { printerId, on }),
  stopPrinter: (printerId) => acting("stop_printer", { printerId }),
  pairingQr: (remote = false) => invoke("pairing_qr", { remote }),
  finishFirstRun: () => acting("finish_first_run"),
  enablePhoneAccess: (ip) => acting("enable_phone_access", { ip }),
  phones: () => invoke("phones"),
  removePhone: (phoneId) => acting("remove_phone", { phoneId }),
  renamePhone: (phoneId, name) => acting("rename_phone", { phoneId, name }),
  grants: () => invoke("grants"),
  createGrant: (name, scopes, printers) => acting("create_grant", { name, scopes, printers }),
  rotateGrantToken: (agentId) => acting("rotate_grant_token", { agentId }),
  revokeGrant: (agentId) => acting("revoke_grant", { agentId }),
  setModelApiKey: (value) => acting("set_model_api_key", { value }),
  killSwitch: async () => {
    const answer = await viaApi({ method: "POST", path: "/v1/kill-switch", body: "{}" });
    if (answer.status >= 300) throw errorOfAnswer(answer);
  },
  logs: (lines) => invoke("logs", { lines }),
  pairBridge: () => acting("pair_bridge"),
  autostartEnabled: () => invoke("autostart_enabled"),
  setAutostart: (on) => acting("set_autostart", { on }),
  windowSettings: () => invoke("window_settings"),
  setKeepRunning: (on) => acting("set_keep_running", { on }),
  quitApp: () => acting("quit_app"),
  updateStatus: () => invoke("update_status"),
  checkForUpdates: () => acting("check_for_updates"),
  setUpdateCheckDaily: (on) => acting("set_update_check_daily", { on }),
  installUpdate: () => acting("install_update"),
  installUpdateWhenIdle: () => acting("install_update_when_idle"),
  cancelUpdateWait: () => acting("cancel_update_wait"),
  api: viaApi,
  projectFile: (fileId) => invoke("project_file", { fileId }),
  exportProject: (projectId, name) => acting("export_project", { projectId, name }),
  importProject: () => acting("import_project"),
  showInFolder: (projectId, fileId) => acting("show_in_folder", { projectId, fileId }),
  installInfo: () => invoke("install_info"),
  thirdPartyNotices: () => invoke("third_party_notices"),
  printFile: (printerId) => acting("print_file", { printerId }),
  printAgain: (jobId) => acting("print_again", { jobId }),
  exportActivity: (filter) => acting("export_activity", { filter }),
  backUp: () => acting("back_up"),
  restoreBackup: () => acting("restore_backup"),
  openDataFolder: () => acting("open_data_folder"),
  restartServer: () => acting("restart_server"),
  saveSupportBundle: () => acting("save_support_bundle"),
  setOpenAiCompatibleApiKey: (value) => acting("set_openai_compatible_api_key", { value }),
  removeModelApiKey: (name) => acting("remove_model_api_key", { name }),
  copySecretText: (text) => acting("copy_secret_text", { text }),
  addToClaudeDesktop: (name, scopes, printers) => acting("add_to_claude_desktop", { name, scopes, printers }),
  scanEngine: () => invoke("scan_engine"),
  addScanEngine: () => acting("add_scan_engine"),
  updateScanEngine: () => acting("update_scan_engine"),
  removeScanEngine: () => acting("remove_scan_engine"),
  fixFirewall: () => acting("fix_firewall"),
  chooseSlicer: () => acting("choose_slicer"),
  saveDiagnostics: () => acting("save_diagnostics"),
  setRemoteLink: (enabled) => acting("set_remote_link", { enabled }),
  setPhoneRemote: (phoneId, on) => acting("set_phone_remote", { phoneId, on }),
  disconnectRemotePhone: (phoneId) => acting("disconnect_remote_phone", { phoneId }),
  claudeOnThisPc: () => invoke("claude_on_this_pc"),
  setClaudeOnThisPc: (on) => acting("set_claude_on_this_pc", { on }),
  onNotification: async (handler) => {
    const stop = await listen<[string, string]>("refab://notification", (event) => {
      const [title, body] = event.payload;
      handler({ title, body });
    });
    return stop;
  },
  onConfirmQuit: async (handler) => listen<QuitQuestion>("refab://confirm-quit", (event) => handler(event.payload)),
};

/** The server's error body as a UiError. */
export function errorOfAnswer(answer: WindowAnswer): UiError {
  try {
    const parsed = JSON.parse(answer.body) as { error?: { code?: unknown; message?: unknown } };
    if (parsed.error && typeof parsed.error.code === "string") {
      return { code: parsed.error.code, message: String(parsed.error.message ?? parsed.error.code) };
    }
  } catch {
    // Not JSON.
  }
  return { code: `http_${answer.status}`, message: "That did not go through. Try again." };
}
