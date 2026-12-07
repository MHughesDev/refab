// The window's words for what the server says (app-ui.md, "Plain words, not
// system words"; desktop-app.md "Content"): sources, levelling, who did
// what, times. Never an ID, a state name or a code.

import type { ActivityRecord, PrinterProfile, ProfileValue } from "./server";

/** Where a profile value came from. */
export function sourceWord(source: ProfileValue["source"]): string {
  switch (source) {
    case "person":
      return "Set by you";
    case "detected":
      return "From printer";
    case "catalog":
      return "Usual for this model";
    default:
      return "Not known";
  }
}

const LEVELING: Record<string, string> = {
  none: "None",
  manual: "By hand",
  abl: "Automatic (probe)",
  mesh: "Automatic (mesh)",
};

export function levelingWord(v: string): string {
  return LEVELING[v] ?? "Other";
}

const NOZZLE_MATERIAL: Record<string, string> = {
  brass: "brass",
  hardened_steel: "hardened steel",
  stainless_steel: "stainless steel",
  copper: "copper",
  ruby: "ruby",
  tungsten_carbide: "tungsten carbide",
};

/** One line of `This printer`: label, value in words and its source. */
export interface ProfileLine {
  id: string;
  label: string;
  value: string;
  source: string;
}

const n = (v: number) => (Number.isInteger(v) ? String(v) : String(Math.round(v * 100) / 100));

/** Every value of the effective profile, in the page's order, with its source. */
export function profileLines(profile: PrinterProfile): ProfileLine[] {
  const v = profile.values;
  const line = (id: string, label: string, pv: ProfileValue | undefined, text: (x: never) => string): ProfileLine => ({
    id,
    label,
    value: pv && pv.value !== null && pv.value !== undefined ? text(pv.value as never) : "—",
    source: sourceWord(pv?.value === null || pv?.value === undefined ? null : pv.source),
  });
  const material = v.nozzle_material?.value ? ` ${NOZZLE_MATERIAL[v.nozzle_material.value] ?? ""}`.trimEnd() : "";
  return [
    {
      id: "model",
      label: "Model",
      value: profile.catalog_profile?.name ?? "—",
      source: profile.catalog_profile ? "Chosen by you" : "Not known",
    },
    line("firmware", "Firmware", v.firmware, (x: string) => x),
    line("bed", "Bed size", v.build_volume_mm, (x: { x: number; y: number; z: number }) => `${n(x.x)} × ${n(x.y)} × ${n(x.z)} mm`),
    line("nozzle", "Nozzle", v.nozzle_diameter_mm, (x: number) => `${n(x)} mm${material}`),
    line("extruder", "Extruder", v.extruder, (x: string) => (x === "direct" ? "Direct drive" : x === "bowden" ? "Bowden" : "Other")),
    line("leveling", "Bed levelling", v.leveling, (x: string) => levelingWord(x)),
    line("mesh", "Saved mesh", v.mesh_saved, (x: boolean) => (x ? "Yes" : "No")),
    line("probe", "Probe offset", v.probe_offset_mm, (x: { x?: number; y?: number; z: number }) =>
      [x.x !== undefined ? `X ${n(x.x)}` : undefined, x.y !== undefined ? `Y ${n(x.y)}` : undefined, `Z ${n(x.z)} mm`].filter(Boolean).join(" · "),
    ),
    line("heated-bed", "Heated bed", v.heated_bed, (x: boolean) => (x ? "Yes" : "No")),
    line("speed", "Max speed", v.max_speed_mm_s, (x: number) => `${n(x)} mm/s`),
    line("accel", "Max acceleration", v.max_accel_mm_s2, (x: number) => `${n(x)} mm/s²`),
    line("hottest-nozzle", "Hottest nozzle", v.max_nozzle_c, (x: number) => `${n(x)}°`),
    line("hottest-bed", "Hottest bed", v.max_bed_c, (x: number) => `${n(x)}°`),
  ];
}

/** `14:02`, or `Yesterday`, `Mon`, `3 Dec` for older times. */
export function whenWord(atMs: number, nowMs: number): string {
  const at = new Date(atMs);
  const now = new Date(nowMs);
  const sameDay = at.toDateString() === now.toDateString();
  if (sameDay) return at.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  const days = Math.floor((new Date(now.toDateString()).getTime() - new Date(at.toDateString()).getTime()) / 86_400_000);
  if (days === 1) return "Yesterday";
  if (days < 7) return at.toLocaleDateString([], { weekday: "short" });
  return at.toLocaleDateString([], { day: "numeric", month: "short" });
}

/** `14:02` from an RFC 3339 time or Unix seconds. */
export function clock(at: string | number | undefined | null): string | null {
  if (at === undefined || at === null) return null;
  const ms = typeof at === "number" ? at * 1000 : Date.parse(at);
  if (!Number.isFinite(ms)) return null;
  return new Date(ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
}

/** `1 h 12 min`, `38 min`. */
export function durationWord(seconds: number | null | undefined): string | null {
  if (seconds === null || seconds === undefined || !Number.isFinite(seconds) || seconds <= 0) return null;
  const total = Math.max(1, Math.round(seconds / 60));
  const h = Math.floor(total / 60);
  const m = total % 60;
  return h > 0 ? `${h} h ${String(m).padStart(2, "0")} min` : `${m} min`;
}

const ACTIONS: Record<string, string> = {
  "printer.added": "Added a printer",
  "printer.add_failed": "Could not add a printer",
  "printer.removed": "Removed a printer",
  "printer.scan": "Looked for printers",
  "printer.capabilities_detected": "Read the printer's details",
  "printer.set_temperature": "Set a temperature",
  "printer.home": "Homed the printer",
  "printer.move": "Moved the printer's axes",
  "printer.query": "Asked the printer a question",
  "printer.stop": "Stopped the printer",
  "printer.emergency_stop": "Stopped the printer",
  "job.created": "Added a print",
  "job.queued": "Queued a print",
  "job.request_print": "Asked to print",
  "job.approved": "Approved a print",
  "job.denied": "Said not now to a print",
  "job.cancelled": "Cancelled a print",
  "job.started": "Started a print",
  "job.completed": "Finished a print",
  "job.failed": "A print failed",
  "job.pause_sent": "Paused a print",
  "job.resume_sent": "Resumed a print",
  "job.bed_clear_confirmed": "Checked the bed",
  "settings.changed": "Changed settings",
  "settings.change_refused": "A settings change was refused",
  "settings.reverted": "Went back to earlier settings",
  "kill_switch.engaged": "Turned the kill switch on",
  "kill_switch.released": "Released the kill switch",
  "phone.paired": "Paired a phone",
  "phone.renamed": "Renamed a phone",
  "phone.removed": "Removed a phone",
  "grant.created": "Added an agent",
  "grant.changed": "Changed an agent",
  "grant.revoked": "Revoked an agent",
  "grant.token_rotated": "Made a new agent token",
  "secret.set": "Saved a key",
  "tool.called": "Used a tool",
  "human_only.refused": "Tried something only you can do",
  "file.stored": "Added a file",
};

const PREFIXES: [string, string][] = [
  ["printer.", "Printer activity"],
  ["job.", "Print activity"],
  ["settings.", "Settings activity"],
  ["design.", "Design activity"],
  ["project.", "Project activity"],
  ["phone.", "Phone activity"],
  ["grant.", "Agent activity"],
];

/** What happened, in words. */
export function actionWord(action: string): string {
  return ACTIONS[action] ?? PREFIXES.find(([p]) => action.startsWith(p))?.[1] ?? "Activity";
}

/** Who did it: you at the PC, a phone by name, the Assistant, an agent by name. */
export function whoWord(
  record: Pick<ActivityRecord, "actor_kind" | "actor_id">,
  names: { phones: Map<string, string>; agents: Map<string, { name: string; kind: string }> },
): string {
  const id = record.actor_id ?? "";
  switch (record.actor_kind) {
    case "person":
      if (id === "tray") return "You (PC)";
      if (id.startsWith("phone:")) {
        const name = names.phones.get(id.slice("phone:".length));
        return name ? `You (${name})` : "You (phone)";
      }
      return "You";
    case "agent": {
      const agent = names.agents.get(id);
      if (agent?.kind === "assistant") return "Assistant";
      return agent?.name ?? "An agent";
    }
    case "bridge":
      return "This PC";
    default:
      return "Refab";
  }
}

/** One activity line: what, and on which printer; refusals say so. */
export function activityWhat(record: ActivityRecord, printerName: (id: string) => string | undefined): string {
  const what = actionWord(record.action);
  const printer = record.printer_id ? printerName(record.printer_id) : undefined;
  const result = record.result === "refused" ? " · refused" : record.result === "error" ? " · failed" : "";
  return `${what}${printer ? ` · ${printer}` : ""}${result}`;
}

/** The bridge core's state of a printer, as the tray reports it. */
export type CoreState = { kind?: string; code?: string; message?: string } | null | undefined;

/**
 * What to do about a printer that is offline or in an error, by the error's
 * code (desktop-app.md, the printer page's `Connection`); `null` otherwise.
 */
export function reconnectHint(state: CoreState): string | null {
  const kind = state?.kind;
  if (kind !== "offline" && kind !== "error") return null;
  switch (kind === "error" ? state?.code : undefined) {
    case "firmware":
      return "The printer stopped itself (its screen may say it halted). Press its reset button, or switch it off and unplug its USB cable for 10 seconds, then press Reconnect.";
    case "timeout":
      return "The printer isn't answering. If its screen says it halted, reset it: press its reset button, or switch it off and unplug its USB cable for 10 seconds. Then press Reconnect.";
    case "emergency_stop":
      return "Stopped with Stop. Press Reconnect when you want to use it again.";
    default:
      return "Check that it is switched on and its cable is plugged in. Refab tries again every few seconds; Reconnect tries now.";
  }
}

/** Reconnect waits while a job is printing on the printer. */
export function canReconnect(state: CoreState): boolean {
  return !!state && !["printing", "paused", "preparing", "finishing"].includes(state.kind ?? "");
}
