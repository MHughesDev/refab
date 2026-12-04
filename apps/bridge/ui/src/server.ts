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
import type { AddPrinterRequest, AddPrinterResponse, AppEvent, ApiRequest, ApiResponse, ApiTransport, JobRecord, PrinterProfile, Sourced } from "@refab/client";
import type { WindowAnswer, WindowRequest } from "./api";
import type { TrayApi } from "./api";

/** Words for a command Rust refused, or one that never got an answer. */
export const SERVER_DOWN_MESSAGE =
  "The Refab server on this PC is not answering right now. It is being restarted; this page updates when it is back.";

function errorBody(code: string, message: string): string {
  return JSON.stringify({ error: { code, message } });
}

/** A transport over the `api` command. */
export function createWindowTransport(tray: Pick<TrayApi, "api">): ApiTransport {
  return transportOver((request) => tray.api(request));
}

/** A transport over one of the app's commands that answers like `api`. */
function transportOver(send: (request: WindowRequest) => Promise<WindowAnswer>): ApiTransport {
  return {
    async request(r: ApiRequest): Promise<ApiResponse> {
      const request: WindowRequest = { method: r.method, path: r.path, body: r.body };
      try {
        return await send(request);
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

/** A value of the effective profile and where it came from (printers-api.md, "Printer profile"): the shared client's type. */
export type ProfileValue<T = unknown> = Sourced<T>;
/** `GET /v1/printers/{printer_id}/profile` → `{profile}`: the shared client's type and method. */
export type { PrinterProfile };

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

/** `GET /v1/activity`'s filters (jobs-api.md, "Activity"). */
export interface ActivityQuery {
  limit?: number;
  before?: string;
  /** `person`, `agent`, `bridge`, `system`, `tray`, `phone:<id>` or an agent's ID. */
  actor?: string;
  printer_id?: string;
  /** RFC 3339. */
  since?: string;
  until?: string;
}

/** One page of the activity log. */
export interface ActivityPage {
  activity: ActivityRecord[];
  next_before: string | null;
}

/**
 * The shared client plus the routes only the window reads. The Assistant's
 * types and routes are the shared client's (`AssistantDocument`,
 * `getAssistant`, `changeAssistantSettings`, `checkAssistantConnection`,
 * `listAssistantModels`): the window keeps no copy.
 */
export class WindowApi extends RefabApi {
  async listActivity(limit = 20): Promise<ActivityRecord[]> {
    return (await this.call<{ activity: ActivityRecord[] }>("GET", `/v1/activity?limit=${limit}`)).activity;
  }

  /** One page of the activity log, newest first. */
  async activityPage(q: ActivityQuery): Promise<ActivityPage> {
    const params = Object.entries(q)
      .filter(([, v]) => v !== undefined && v !== "")
      .map(([k, v]) => `${k}=${encodeURIComponent(String(v))}`);
    const answer = await this.call<{ activity: ActivityRecord[]; next_before?: string | null }>(
      "GET",
      `/v1/activity?${params.join("&")}`,
    );
    return { activity: answer.activity, next_before: answer.next_before ?? null };
  }

  /** Every job, newest first (`GET /v1/jobs?limit=200`). */
  async allJobs(): Promise<JobRecord[]> {
    return (await this.call<{ jobs: JobRecord[] }>("GET", "/v1/jobs?limit=200")).jobs;
  }

  /** A file's name and size (`GET /v1/files/{file_id}`). */
  async fileFacts(fileId: string): Promise<{ name: string; size_bytes: number; project_id?: string | null }> {
    return (await this.call<{ file: { name: string; size_bytes: number; project_id?: string | null } }>("GET", `/v1/files/${encodeURIComponent(fileId)}`)).file;
  }

  async listEvents(after?: string): Promise<AppEvent[]> {
    const q = after ? `?after=${encodeURIComponent(after)}` : "";
    return (await this.call<{ events: AppEvent[] }>("GET", `/v1/notifications${q}`)).events;
  }

  /** Human-only: remove a printer (refused while active, by the window and the server). */
  removePrinter(printerId: string): Promise<unknown> {
    return this.call("DELETE", `/v1/printers/${encodeURIComponent(printerId)}`);
  }
}

/**
 * Human-only: add a network printer with the API key from the window's own
 * secret field, through `add_network_printer` (never the `api` command,
 * which refuses a body with a key). The key is handed to Rust and not kept.
 */
export function addNetworkPrinter(
  tray: Pick<TrayApi, "addNetworkPrinter">,
  request: AddPrinterRequest,
  key: string,
): Promise<AddPrinterResponse> {
  const keyed = new RefabApi(transportOver((r) => tray.addNetworkPrinter(r.body ?? "{}", key)));
  return keyed.addPrinter(request);
}

/**
 * Human-only: **Reach from anywhere** on or off through `set_remote_link`
 * (never the `api` command, which has no route that changes the link):
 * Rust asks for the firewall rule's administrator prompt, then sends
 * `POST /v1/remote-link` with the tray credential. The shared client reads
 * the answer; a declined prompt is a RefabApiError (`firewall_declined`)
 * with the tray's words. `note` is a line about the firewall rule.
 */
export async function switchRemoteLink(
  tray: Pick<TrayApi, "setRemoteLink">,
  enabled: boolean,
): Promise<{ note: string | null }> {
  let note: string | null = null;
  const once = new RefabApi(
    transportOver(async () => {
      const answer = await tray.setRemoteLink(enabled);
      note = answer.note;
      return answer;
    }),
  );
  await once.setRemoteLink(enabled);
  return { note };
}

/** The window's client over the app's commands. */
export function windowApi(tray: Pick<TrayApi, "api">): WindowApi {
  return new WindowApi(createWindowTransport(tray));
}
