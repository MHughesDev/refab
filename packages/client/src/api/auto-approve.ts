// Auto-approve on one printer, as the phone and the window both show it
// (app-ui.md and desktop-app.md, "Per-printer settings (M2)";
// safety-policy.md, "Approval modes"; ADR-0047): the acknowledgment's exact
// words, the limits as a form and back as one settings change, and why the
// system last turned it off. Pure: the server decides every rule; this only
// builds what a person's own save sends.

/** The acknowledgment, exactly as safety-policy.md words it. */
export function ackWords(printerName: string): string {
  return `I'm responsible for keeping the bed of ${printerName} clear. Refab may start prints on it without asking me, within these limits.`;
}

/** How long the acknowledgment holds, ms (7 days). */
export const ACK_LIFETIME_MS = 7 * 24 * 3600 * 1000;

/** `Bed check by you · ends Tue`. */
export function ackLine(at: string | undefined): string {
  const ends = at ? new Date(Date.parse(at) + ACK_LIFETIME_MS) : null;
  if (!ends || Number.isNaN(ends.getTime())) return 'Bed check by you';
  return `Bed check by you · ends ${ends.toLocaleDateString('en-GB', { weekday: 'short' })}`;
}

/** The limits as a person edits them: text fields, empty for "up to the limit" / "any time". */
export interface LimitsForm {
  /** Grant IDs (`agt_…`) on `auto_approve.allowed_agents`. */
  agents: string[];
  /** Materials, comma-separated. */
  materials: string;
  maxNozzleC: string;
  maxBedC: string;
  /** Longest print, minutes. */
  maxDurationMin: string;
  /** `HH:MM`, both empty for any time. */
  hoursFrom: string;
  hoursTo: string;
  /** Prints a day, 1–100. */
  perDay: string;
}

function obj(v: unknown): Record<string, unknown> {
  return v && typeof v === 'object' && !Array.isArray(v) ? (v as Record<string, unknown>) : {};
}

function numText(v: unknown): string {
  return typeof v === 'number' && Number.isFinite(v) ? String(v) : '';
}

/** The form for the resolved `auto_approve` section (as `GET /v1/settings/printer/{id}` nests it). */
export function limitsForm(autoApprove: unknown): LimitsForm {
  const a = obj(autoApprove);
  const hours = obj(a.allowed_hours);
  const duration = a.max_duration_s;
  return {
    agents: Array.isArray(a.allowed_agents) ? a.allowed_agents.filter((x): x is string => typeof x === 'string') : [],
    materials: Array.isArray(a.materials) ? a.materials.filter(x => typeof x === 'string').join(', ') : '',
    maxNozzleC: numText(a.max_nozzle_c),
    maxBedC: numText(a.max_bed_c),
    maxDurationMin: typeof duration === 'number' && Number.isFinite(duration) ? String(Math.round(duration / 60)) : '',
    hoursFrom: typeof hours.start === 'string' ? hours.start : '',
    hoursTo: typeof hours.end === 'string' ? hours.end : '',
    perDay: numText(a.max_jobs_per_day) || '5',
  };
}

/** The keys a limits save writes, and those it unsets (back to "up to the limit" / "any time"). */
export interface LimitsChange {
  set: Record<string, unknown>;
  unset: string[];
}

const CLOCK = /^([01]\d|2[0-3]):[0-5]\d$/;

function whole(text: string, min: number, max: number): number | null | undefined {
  const t = text.trim();
  if (t === '') return null;
  if (!/^\d+$/.test(t)) return undefined;
  const n = Number(t);
  return n >= min && n <= max ? n : undefined;
}

/**
 * The form as one change's writes, or the first field that is not valid,
 * in words. The server checks every value again (caps, ranges); this only
 * keeps an obvious typo from leaving the phone or the window.
 */
export function limitsChange(form: LimitsForm): { change: LimitsChange } | { error: string } {
  const set: Record<string, unknown> = {};
  const unset: string[] = [];
  set['auto_approve.allowed_agents'] = [...form.agents];
  set['auto_approve.materials'] = form.materials
    .split(',')
    .map(m => m.trim())
    .filter(m => m !== '');
  const nozzle = whole(form.maxNozzleC, 1, 500);
  if (nozzle === undefined) return { error: 'Hottest nozzle: a whole number of °C, or empty for up to the limit.' };
  const bed = whole(form.maxBedC, 1, 300);
  if (bed === undefined) return { error: 'Hottest bed: a whole number of °C, or empty for up to the limit.' };
  const minutes = whole(form.maxDurationMin, 1, 60 * 24 * 30);
  if (minutes === undefined) return { error: 'Longest print: a whole number of minutes, or empty for up to the limit.' };
  const perDay = whole(form.perDay, 1, 100);
  if (perDay === undefined || perDay === null) return { error: 'Prints a day: a whole number from 1 to 100.' };
  const from = form.hoursFrom.trim();
  const to = form.hoursTo.trim();
  if ((from === '') !== (to === '') || (from !== '' && (!CLOCK.test(from) || !CLOCK.test(to)))) {
    return { error: 'When: both times as HH:MM, or both empty for any time.' };
  }
  const nullable: Array<[string, unknown]> = [
    ['auto_approve.max_nozzle_c', nozzle],
    ['auto_approve.max_bed_c', bed],
    ['auto_approve.max_duration_s', minutes === null ? null : minutes * 60],
    ['auto_approve.allowed_hours', from === '' ? null : { start: from, end: to }],
  ];
  for (const [key, value] of nullable) {
    if (value === null) unset.push(key);
    else set[key] = value;
  }
  set['auto_approve.max_jobs_per_day'] = perDay;
  return { change: { set, unset } };
}

/** Why the system turned auto-approve off, by `auto_approve.turned_off`'s `detail.reason`. */
export const TURNED_OFF_WORDS: Record<string, string> = {
  fault_pause: 'the print paused because of a fault',
  printer_error: 'the printer reported an error during a print',
  job_failed: 'a print failed',
  job_cancelled: 'a print was cancelled after it started',
  stopped: 'the print was stopped',
  bridge_interruption: 'the PC reported an interruption on the printer',
  kill_switch: 'Stop everything was pressed',
  connection_changed: "the printer's connection changed",
  identity_check: "the printer's identity needs checking",
  ack_expired: 'the bed check is 7 days old',
  printer_removed: 'the printer was removed',
};

/** An activity entry, as far as this reads it. */
export interface ActivityLike {
  action: string;
  detail?: unknown;
}

/**
 * `Turned off: the print was stopped.` while the printer's settings are
 * still the version the system's turn-off wrote (`detail.version`); `null`
 * once anyone changed them since, or when the system never turned it off.
 * `entries` is the printer's activity, newest first.
 */
export function turnedOffLine(entries: ActivityLike[], settingsVersion: number): string | null {
  const off = entries.find(e => e.action === 'auto_approve.turned_off');
  if (!off) return null;
  const d = obj(off.detail);
  if (d.version !== settingsVersion) return null;
  const words = typeof d.reason === 'string' ? TURNED_OFF_WORDS[d.reason] : undefined;
  return `Turned off: ${words ?? 'the system ended it'}.`;
}
