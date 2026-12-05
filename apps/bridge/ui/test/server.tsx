// A fake server behind the window's `api` command, and the live data it
// gives: printers, a bridge, settings, jobs, a profile, an approval.

import { vi, type Mock } from "vitest";
import { render } from "@testing-library/react";
import type { ReactNode } from "react";
import { loadFrame } from "@refab/client";
import type { PrinterRow, TrayApi, TrayStatus, WindowAnswer, WindowRequest } from "../src/api";
import { ApiContext, ServerContext } from "../src/context";
import { EMPTY_LIVE, LiveContext, type Live } from "../src/live";
import { windowApi, type PrinterProfile } from "../src/server";
import { fakeApi, type FakeApi } from "./fake";

export const PRINTER_ID = "prn_01JD7X8K3M5N6P7Q8R9S0T1V2W";
export const DEVICE_ID = "dev_01JD7X8K3M5N6P7Q8R9S0T1V2W";
export const JOB_ID = "job_01JD7X8K3M5N6P7Q8R9S0T1V2W";
export const APPROVAL_ID = "apr_01JD7X8K3M5N6P7Q8R9S0T1V2W";
const NOW_S = 1_800_000_000;

export function profile(): PrinterProfile {
  return {
    printer_id: PRINTER_ID,
    version: 3,
    catalog_profile: { id: "creality_ender_3", name: "Creality Ender 3" },
    values: {
      build_volume_mm: { value: { x: 220, y: 220, z: 250 }, source: "catalog" },
      nozzle_diameter_mm: { value: 0.6, source: "person" },
      firmware: { value: "Marlin 2.1.2", source: "detected" },
      machine_type: { value: "Ender-3", source: "detected" },
      leveling: { value: "manual", source: "catalog" },
      probe_offset_mm: { value: null, source: null },
      max_nozzle_c: { value: 260, source: "catalog" },
      max_bed_c: { value: 110, source: "catalog" },
      // The server sends every value; unknown ones are null with no source.
      nozzle_material: { value: null, source: null },
      extruder: { value: null, source: null },
      mesh_saved: { value: null, source: null },
      heated_bed: { value: null, source: null },
      max_speed_mm_s: { value: null, source: null },
      max_accel_mm_s2: { value: null, source: null },
    },
    temperature_caps: { nozzle_c: 260, bed_c: 110 },
  };
}

export interface World {
  state: "idle" | "printing" | "paused";
  jobs: Record<string, unknown>[];
  autoApproveAvailable: boolean;
  /** `GET /v1/slicer`, and what `POST /v1/slicer/find` finds (G-01). */
  slicer?: unknown;
  foundAgain?: unknown;
  /** A refusal of `PATCH /v1/printers/{printer_id}` (G-01). */
  renameError?: { status: number; code: string; message: string };
  /** The profile `GET …/profile` answers, in place of `profile()`. */
  profile?: PrinterProfile;
  /** A refusal of `PATCH /v1/settings/printer/{printer_id}` (G-04: `409 version_conflict`). */
  settingsError?: { status: number; code: string; message: string };
  /** The approval request's `routed` (M2-05): the router chose the printer. */
  approvalRouted?: boolean;
  /** `GET /v1/remote-link` (R-03); off with no address when absent. */
  remoteLink?: unknown;
}

export function world(overrides: Partial<World> = {}): World {
  return { state: "idle", jobs: [], autoApproveAvailable: false, ...overrides };
}

export function job(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    job_id: JOB_ID,
    name: "Benchy",
    printer_id: PRINTER_ID,
    printer_name: "Ender 3",
    state: "awaiting_approval",
    approval_request_id: APPROVAL_ID,
    created_at: "2027-01-15T10:00:00Z",
    ...overrides,
  };
}

/** A slicer found where its installer put it, and none (`GET /v1/slicer`). */
export const ORCA = {
  found: { kind: "orcaslicer", name: "OrcaSlicer", version: "2.1.1", path: "C:\\Program Files\\OrcaSlicer\\orca-slicer.exe" },
  how: "install_folder",
  chosen: null,
  override: false,
};
export const NO_SLICER = { found: null, how: null, chosen: null, override: false };

/** The server's answers, by method and path. */
export function answer(w: World, r: WindowRequest): WindowAnswer {
  const ok = (body: unknown): WindowAnswer => ({ status: 200, body: JSON.stringify(body) });
  const printer = {
    printer_id: PRINTER_ID,
    device_id: DEVICE_ID,
    name: "Ender 3",
    driver: "marlin",
    connection: { kind: "usb", port: "COM3", baud: 115200 },
    discovery_key: "usb:1a86:7523",
    state: w.state === "paused" ? { kind: "paused", reason: "command" } : { kind: w.state },
    local_settings: { allow_auto_approve: false },
    telemetry: {
      temps: [
        { heater: "nozzle", actual_c: w.state === "idle" ? 24 : 215, target_c: w.state === "idle" ? 0 : 215 },
        { heater: "bed", actual_c: w.state === "idle" ? 23 : 60, target_c: w.state === "idle" ? 0 : 60 },
      ],
      progress_pct: w.state === "idle" ? undefined : 42,
      eta_s: w.state === "idle" ? undefined : 2280,
      layer: w.state === "idle" ? undefined : 63,
    },
  };
  const path = r.path;
  const fail = (e: { status: number; code: string; message: string }): WindowAnswer => ({
    status: e.status,
    body: JSON.stringify({ error: { code: e.code, message: e.message } }),
  });
  if (r.method === "PATCH" && path === `/v1/printers/${PRINTER_ID}`) {
    if (w.renameError) return fail(w.renameError);
    return ok({ printer: { ...printer, name: (JSON.parse(r.body ?? "{}") as { name: string }).name } });
  }
  if (r.method === "PATCH" && path === `/v1/settings/printer/${PRINTER_ID}` && w.settingsError) return fail(w.settingsError);
  if (r.method === "POST" && path === "/v1/printers") {
    return ok({ printer: { ...printer, name: (JSON.parse(r.body ?? "{}") as { name: string }).name } });
  }
  if (r.method === "POST" && path === "/v1/slicer/find") return ok({ slicer: w.foundAgain ?? NO_SLICER });
  if (path === "/v1/slicer" && r.method === "GET") return ok({ slicer: w.slicer ?? ORCA });
  if (r.method !== "GET") return ok({});
  if (path === "/v1/printers") return ok({ printers: [printer] });
  if (path === "/v1/devices")
    return ok({ devices: [{ device_id: DEVICE_ID, name: "This PC", online: true, last_seen_at: NOW_S, revoked: false, config_version: 1 }] });
  if (path === `/v1/settings/printer/${PRINTER_ID}`)
    return ok({
      scope: "printer",
      id: PRINTER_ID,
      version: 3,
      layer: {},
      resolved: { approval_mode: "always_ask", safety: { max_nozzle_c: 260, max_bed_c: 110, require_bed_clear: true }, auto_approve: { bed_clear_ack: null } },
      violations: [],
      local: { allow_auto_approve: false },
    });
  if (path.startsWith("/v1/jobs?")) return ok({ jobs: w.jobs });
  if (path === "/v1/kill-switch") return ok({ kill_switch: { engaged: false } });
  if (path === "/v1/remote-link")
    return ok(w.remoteLink ?? { enabled: false, port: 47102, addresses: [], nat: "unknown", phones_connected: 0 });
  if (path === `/v1/printers/${PRINTER_ID}/profile`) return ok({ profile: w.profile ?? profile() });
  if (path === `/v1/approvals/${APPROVAL_ID}`)
    return ok({
      approval_request: {
        approval_request_id: APPROVAL_ID,
        job_id: JOB_ID,
        status: "pending",
        job_name: "Benchy",
        printer_id: PRINTER_ID,
        printer_name: "Ender 3",
        material: "PLA",
        nozzle_c: 215,
        bed_c: 60,
        estimated_s: 4320,
        requested_by: { kind: "agent", name: "Refab Assistant" },
        bed_clear_required: true,
        routed: w.approvalRouted ?? false,
      },
    });
  if (path.startsWith("/v1/activity"))
    return ok({
      activity: [
        {
          activity_id: "act_01JD7X8K3M5N6P7Q8R9S0T1V2W",
          at: NOW_S - 60,
          actor_kind: "person",
          actor_id: null,
          action: "printer.added",
          printer_id: PRINTER_ID,
          subject: PRINTER_ID,
          result: "ok",
          detail: null,
        },
      ],
    });
  if (path.startsWith("/v1/notifications")) return ok({ events: [] });
  return { status: 404, body: JSON.stringify({ error: { code: "not_found", message: "Not found." } }) };
}

export function status(): TrayStatus {
  return {
    server: { state: "running", loopback: "127.0.0.1:8484", lan: null, waiting_for_prints: null, starts: 1 },
    bridge: { paired: true, link: "connected", message: null },
    phone_access: { on: false, address: null, choices: [] },
    firewall: { checked: true, phones: "in_place", workers: "in_place", can_fix: true, fixing: false, message: null, rules: [] },
    printing: false,
    update_waiting: null,
    version: "0.1.0",
  };
}

export function trayRow(w: World): PrinterRow {
  return {
    printer_id: PRINTER_ID,
    name: "Ender 3",
    state: { kind: w.state },
    job_id: null,
    allow_auto_approve: false,
    auto_approve_available: w.autoApproveAvailable,
  };
}

export type Tray = FakeApi & { api: Mock<TrayApi["api"]> };

/** A tray whose `api` answers from the world, plus the live data it gives. */
export async function setUp(w: World = world(), overrides: Parameters<typeof fakeApi>[0] = {}) {
  const tray = fakeApi({
    api: (r) => Promise.resolve(answer(w, r)),
    grants: () => Promise.resolve([]),
    phones: () => Promise.resolve([]),
    windowSettings: () => Promise.resolve({ keep_running_when_closed: true }),
    autostartEnabled: () => Promise.resolve(false),
    onNotification: () => Promise.resolve(() => {}),
    onConfirmQuit: () => Promise.resolve(() => {}),
    ...overrides,
  }) as Tray;
  const server = windowApi(tray);
  const frame = await loadFrame(server, NOW_S);
  const live: Live = {
    ...EMPTY_LIVE,
    status: status(),
    rows: [trayRow(w)],
    frame,
    phones: [],
    lastOk: NOW_S * 1000,
    now: NOW_S * 1000,
    history: { [PRINTER_ID]: [{ t: NOW_S * 1000 - 60_000, nozzle: 200, nozzleTarget: 215, bed: 58, bedTarget: 60 }] },
    refresh: vi.fn(),
  };
  const show = (ui: ReactNode) =>
    render(
      <ApiContext.Provider value={tray}>
        <ServerContext.Provider value={server}>
          <LiveContext.Provider value={live}>{ui}</LiveContext.Provider>
        </ServerContext.Provider>
      </ApiContext.Provider>,
    );
  return { tray, server, live, show };
}
