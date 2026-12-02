// The tray window's only way to act: the tray app's own commands
// (apps/bridge/src-tauri/src/shell). The window never talks to the server,
// a printer or the internet (ADR-0019).
//
// Secrets typed here (a printer access code, the model API key) are passed
// to their command and nowhere else: nothing in this window logs, stores or
// shows them again. There is no console output anywhere in src/.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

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

export interface TrayStatus {
  server: ServerStatus;
  bridge: BridgeStatus;
  phone_access: PhoneAccess;
  printing: boolean;
  update_waiting: string | null;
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

export interface Phone {
  phone_id: string;
  name: string;
  paired_at: string;
  last_seen: string | null;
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

export interface GrantWithToken {
  grant: Grant;
  token: string;
}

/** An error from a tray command. Never holds a secret. */
export interface UiError {
  code: string;
  message: string;
}

export interface TrayNotification {
  title: string;
  body: string;
}

export interface TrayApi {
  status(): Promise<TrayStatus>;
  printers(): Promise<PrinterRow[]>;
  setAccessCode(printerId: string, code: string): Promise<void>;
  setAllowAutoApprove(printerId: string, on: boolean): Promise<boolean>;
  stopPrinter(printerId: string): Promise<StopResult>;
  pairingQr(): Promise<QrView>;
  enablePhoneAccess(ip: string): Promise<PhoneAccessChange>;
  phones(): Promise<Phone[]>;
  removePhone(phoneId: string): Promise<void>;
  grants(): Promise<Grant[]>;
  createGrant(name: string, scopes: string[], printers: string[] | null): Promise<GrantWithToken>;
  rotateGrantToken(agentId: string): Promise<string>;
  revokeGrant(agentId: string): Promise<Grant>;
  setModelApiKey(value: string): Promise<void>;
  killSwitch(): Promise<void>;
  logs(lines: number): Promise<string[]>;
  pairBridge(): Promise<BridgeStatus>;
  autostartEnabled(): Promise<boolean>;
  setAutostart(on: boolean): Promise<boolean>;
  /** Notifications the tray showed; returns the unsubscribe function. */
  onNotification(handler: (n: TrayNotification) => void): Promise<() => void>;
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

/** The real commands, over Tauri's IPC. Argument names are camelCase. */
export const tauriApi: TrayApi = {
  status: () => invoke("status"),
  printers: () => invoke("printers"),
  setAccessCode: (printerId, code) => invoke("set_access_code", { printerId, code }),
  setAllowAutoApprove: (printerId, on) => invoke("set_allow_auto_approve", { printerId, on }),
  stopPrinter: (printerId) => invoke("stop_printer", { printerId }),
  pairingQr: () => invoke("pairing_qr"),
  enablePhoneAccess: (ip) => invoke("enable_phone_access", { ip }),
  phones: () => invoke("phones"),
  removePhone: (phoneId) => invoke("remove_phone", { phoneId }),
  grants: () => invoke("grants"),
  createGrant: (name, scopes, printers) => invoke("create_grant", { name, scopes, printers }),
  rotateGrantToken: (agentId) => invoke("rotate_grant_token", { agentId }),
  revokeGrant: (agentId) => invoke("revoke_grant", { agentId }),
  setModelApiKey: (value) => invoke("set_model_api_key", { value }),
  killSwitch: () => invoke("kill_switch"),
  logs: (lines) => invoke("logs", { lines }),
  pairBridge: () => invoke("pair_bridge"),
  autostartEnabled: () => invoke("autostart_enabled"),
  setAutostart: (on) => invoke("set_autostart", { on }),
  onNotification: async (handler) => {
    const stop = await listen<[string, string]>("refab://notification", (event) => {
      const [title, body] = event.payload;
      handler({ title, body });
    });
    return stop;
  },
};
