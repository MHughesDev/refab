// The server's API in the window: the shared client (packages/client) over
// a transport that calls the app's `api` command (desktop-app.md, "How the
// window reaches the server"). The transport holds no address and no
// credential: Rust adds both. A route that acts takes the press of the
// control that called it (press.ts); without one the call is refused before
// anything is sent.
//
// Every failure becomes a RefabApiError with the window's own words, never
// the phone's "same network" wording: the server is on this PC.

import { RefabApi } from "@refab/client";
import type { AddPrinterRequest, AddPrinterResponse, AppEvent, ApiRequest, ApiResponse, ApiTransport } from "@refab/client";
import type { WindowRequest } from "./api";
import type { TrayApi } from "./api";

/** Words for a command Rust refused, or one that never got an answer. */
export const SERVER_DOWN_MESSAGE =
  "The Refab server on this PC is not answering right now. It is being restarted; this page updates when it is back.";

function errorBody(code: string, message: string): string {
  return JSON.stringify({ error: { code, message } });
}

/** A transport over the `api` command. */
export function createWindowTransport(tray: Pick<TrayApi, "api">): ApiTransport {
  return {
    async request(r: ApiRequest): Promise<ApiResponse> {
      const request: WindowRequest = { method: r.method, path: r.path, body: r.body };
      try {
        return await tray.api(request);
      } catch (e) {
        // A refusal from Rust (no press, a route the window may not call)
        // or no answer: shown as an error from the server, in our words.
        const code = e && typeof e === "object" && "code" in e && typeof e.code === "string" ? e.code : "server_down";
        const message =
          e && typeof e === "object" && "message" in e && typeof e.message === "string" && code !== "server_down"
            ? e.message
            : SERVER_DOWN_MESSAGE;
        const status = code === "not_user_activated" || code === "not_allowed" ? 403 : 503;
        return { status, body: errorBody(code, message) };
      }
    },
  };
}

/** A value of the effective profile and where it came from (printers-api.md, "Printer profile"). */
export interface ProfileValue<T = unknown> {
  value: T | null;
  source: "person" | "detected" | "catalog" | null;
}

/** `GET /v1/printers/{printer_id}/profile` → `{profile}`. */
export interface PrinterProfile {
  printer_id: string;
  catalog_profile: { id: string; name: string } | null;
  values: {
    build_volume_mm?: ProfileValue<{ x: number; y: number; z: number }>;
    nozzle_diameter_mm?: ProfileValue<number>;
    nozzle_material?: ProfileValue<string>;
    extruder?: ProfileValue<string>;
    leveling?: ProfileValue<string>;
    mesh_saved?: ProfileValue<boolean>;
    heated_bed?: ProfileValue<boolean>;
    probe_offset_mm?: ProfileValue<{ x?: number; y?: number; z: number }>;
    max_nozzle_c?: ProfileValue<number>;
    max_bed_c?: ProfileValue<number>;
    max_speed_mm_s?: ProfileValue<number>;
    max_accel_mm_s2?: ProfileValue<number>;
    firmware?: ProfileValue<string>;
    [field: string]: ProfileValue | undefined;
  };
  temperature_caps: { nozzle_c: number | null; bed_c: number | null };
}

/** One entry of the activity log (`GET /v1/activity`). */
export interface ActivityRecord {
  activity_id: string;
  /** Unix seconds. */
  at: number;
  actor_kind: string;
  actor_id: string | null;
  action: string;
  printer_id: string | null;
  subject: string | null;
  result: string;
  detail: unknown;
}

/** The finished job's fields the window reads beyond the shared client's. */
export interface AddPrinterWithCode extends AddPrinterRequest {
  /** A network printer's access code, typed at the PC: sent once, never shown. */
  access_code?: string;
}

/** The shared client plus the routes only the window reads. */
export class WindowApi extends RefabApi {
  async getPrinterProfile(printerId: string): Promise<PrinterProfile> {
    return (await this.call<{ profile: PrinterProfile }>("GET", `/v1/printers/${encodeURIComponent(printerId)}/profile`)).profile;
  }

  async listActivity(limit = 20): Promise<ActivityRecord[]> {
    return (await this.call<{ activity: ActivityRecord[] }>("GET", `/v1/activity?limit=${limit}`)).activity;
  }

  async listEvents(after?: string): Promise<AppEvent[]> {
    const q = after ? `?after=${encodeURIComponent(after)}` : "";
    return (await this.call<{ events: AppEvent[] }>("GET", `/v1/notifications${q}`)).events;
  }

  /** Human-only: remove a printer (refused while active, by the window and the server). */
  removePrinter(printerId: string): Promise<unknown> {
    return this.call("DELETE", `/v1/printers/${encodeURIComponent(printerId)}`);
  }

  /** Human-only: add a printer, with a network printer's access code when one was typed. */
  addPrinterWithCode(request: AddPrinterWithCode): Promise<AddPrinterResponse> {
    return this.call("POST", "/v1/printers", request);
  }
}

/** The window's client over the app's commands. */
export function windowApi(tray: Pick<TrayApi, "api">): WindowApi {
  return new WindowApi(createWindowTransport(tray));
}
