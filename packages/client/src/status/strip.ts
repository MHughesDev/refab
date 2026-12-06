// What the frame shows of each printer (app-ui.md): plain UI, never through
// any agent (ADR-0021). For each printer: its chip's mark and one word, its
// status in plain words, progress, temperatures, when the PC last heard from
// it, and its approval mode with the tray's "Allow auto-approve" tick
// (safety-policy.md "Approval modes"). Never a state name, an ID or a code.

import type { PrinterState, Telemetry } from '@refab/protocol';
import type { RefabApi } from '../api/client.ts';
import type { ApprovalModeValue, DeviceRecord, PrinterRecord, PrinterSettingsDoc } from '../api/types.ts';

export type StripTone = 'ready' | 'busy' | 'attention' | 'offline';

/** A status mark (app-ui.md, "Design"): a ring while printing, else a dot in a status colour. */
export type StatusMark = 'printing' | 'ready' | 'busy' | 'needs_you' | 'offline';

/** One heater's reading, rounded to whole degrees. */
export interface HeaterReading {
  actual: number;
  /** The target; `undefined` when the heater is off. */
  target?: number;
}

export interface StripItem {
  printerId: string;
  name: string;
  /** The status in plain words, with the reason for a pause or an error: `Paused: filament ran out`. */
  stateLabel: string;
  tone: StripTone;
  /** 0–100 while printing. */
  progressPct?: number;
  /** Estimated seconds left, while printing or paused. */
  etaS?: number;
  /** Current layer, while printing or paused. */
  layer?: number;
  /** `Nozzle 200/200 °C · Bed 60/60 °C`; when not online, `Last reading Nozzle 21 °C · Bed 21 °C, 1 h ago`. */
  temps?: string;
  /** Only while online: an offline printer's last reading is not current. */
  nozzle?: HeaterReading;
  bed?: HeaterReading;
  /** Unix seconds: when the printer itself last answered (`seen_at`), else the last traffic from its bridge on the PC. */
  lastSeenAt: number | null;
  /** `Last seen 2 min ago`. */
  lastSeenLabel: string;
  /** The PC's bridge is online and the printer reports, and not as offline. */
  online: boolean;
  /** The approval mode set in the app or the tray; `null` if not loaded. */
  approvalMode: ApprovalModeValue | null;
  /** The tray's "Allow auto-approve" tick on the PC; `null` if not reported. */
  pcAllowsAutoApprove: boolean | null;
  /** The approval mode in plain words: `Always ask me`, `Auto-approve`, … */
  approvalLabel: string;
  /** The chip's one short word: `42%`, `Ready`, `Heating`, `Paused`, `Busy`, `Offline`, `Error`, `Needs you`. */
  word: string;
  /** The chip's mark. */
  mark: StatusMark;
  /** Printing, paused, preparing, or a heater with a target above 0: what Stop counts. */
  active: boolean;
}

const PAUSE_LABELS: Record<string, string> = {
  command: 'Paused',
  runout: 'Paused: filament ran out',
  thermal: 'Paused: temperature problem',
  error: 'Paused: printer error',
  failed_print: 'Paused: print may have failed',
  interrupted: 'Paused: print was interrupted',
  panel: 'Paused on the printer',
};

export function stateOf(state: PrinterState | null, online: boolean): { label: string; tone: StripTone } {
  if (!online) return { label: 'Offline: the PC is not connected', tone: 'offline' };
  if (!state) return { label: 'Waiting for the printer', tone: 'offline' };
  switch (state.kind) {
    case 'offline':
      return { label: 'Offline', tone: 'offline' };
    case 'idle':
      return { label: 'Ready', tone: 'ready' };
    case 'preparing':
      return { label: 'Heating', tone: 'busy' };
    case 'printing':
      return { label: 'Printing', tone: 'busy' };
    case 'paused':
      return { label: PAUSE_LABELS[state.reason] ?? 'Paused', tone: state.reason === 'command' ? 'busy' : 'attention' };
    case 'finishing':
      return { label: 'Finishing', tone: 'busy' };
    case 'busy':
      return { label: 'Busy', tone: 'busy' };
    case 'error':
      return { label: `Error: ${state.message}`, tone: 'attention' };
    default:
      return { label: 'Error', tone: 'attention' };
  }
}

function tempsOf(t: Telemetry | null): string | undefined {
  if (!t || t.temps.length === 0) return undefined;
  const name = { nozzle: 'Nozzle', bed: 'Bed', chamber: 'Chamber' } as const;
  return t.temps
    .map(r => `${name[r.heater]} ${Math.round(r.actual_c)}${typeof r.target_c === 'number' && r.target_c > 0 ? `/${Math.round(r.target_c)}` : ''} °C`)
    .join(' · ');
}

/** An offline printer's last temperatures, never as current: `Last reading Nozzle 21 °C · Bed 21 °C, 1 h ago`. */
function lastReadingOf(t: Telemetry | null, at: number | null, nowS: number): string | undefined {
  if (!t || t.temps.length === 0) return undefined;
  const name = { nozzle: 'Nozzle', bed: 'Bed', chamber: 'Chamber' } as const;
  const temps = t.temps.filter(r => Number.isFinite(r.actual_c)).map(r => `${name[r.heater]} ${Math.round(r.actual_c)} °C`).join(' · ');
  if (!temps) return undefined;
  return at === null ? `Last reading ${temps}` : `Last reading ${temps}, ${agoLabel(at, nowS)}`;
}

function readingOf(t: Telemetry | null, heater: 'nozzle' | 'bed'): HeaterReading | undefined {
  const r = t?.temps.find(x => x.heater === heater);
  if (!r || !Number.isFinite(r.actual_c)) return undefined;
  return { actual: Math.round(r.actual_c), target: typeof r.target_c === 'number' && r.target_c > 0 ? Math.round(r.target_c) : undefined };
}

function heating(t: Telemetry | null): boolean {
  return !!t && t.temps.some(r => typeof r.target_c === 'number' && r.target_c > 0);
}

/** The chip's mark and one word (app-ui.md, "Header"). A job waiting for the person is added by the frame. */
export function chipStatus(state: PrinterState | null, online: boolean, telemetry: Telemetry | null): { word: string; mark: StatusMark } {
  if (!online || !state) return { word: 'Offline', mark: 'offline' };
  switch (state.kind) {
    case 'printing': {
      const pct = telemetry?.progress_pct;
      return { word: typeof pct === 'number' ? `${Math.round(Math.max(0, Math.min(100, pct)))}%` : 'Printing', mark: 'printing' };
    }
    case 'paused':
      // A pause the printer made itself is a fault: resuming needs a person (ADR-0023).
      return state.reason === 'command' ? { word: 'Paused', mark: 'busy' } : { word: 'Needs you', mark: 'needs_you' };
    case 'preparing':
      return { word: 'Heating', mark: 'busy' };
    case 'idle':
      return heating(telemetry) ? { word: 'Heating', mark: 'busy' } : { word: 'Ready', mark: 'ready' };
    case 'finishing':
    case 'busy':
      return { word: 'Busy', mark: 'busy' };
    case 'offline':
      return { word: 'Offline', mark: 'offline' };
    default:
      return { word: 'Error', mark: 'needs_you' };
  }
}

/** Whether Stop counts the printer as active (app-ui.md, "Stop and the kill switch"). */
export function isActive(state: PrinterState | null, telemetry: Telemetry | null): boolean {
  const kind = state?.kind;
  return kind === 'printing' || kind === 'paused' || kind === 'preparing' || heating(telemetry);
}

/** "just now", "5 min ago", "2 h ago", "3 d ago". */
export function agoLabel(at: number, nowS: number): string {
  const ago = Math.max(0, nowS - at);
  if (ago < 60) return 'just now';
  if (ago < 3600) return `${Math.floor(ago / 60)} min ago`;
  if (ago < 86400) return `${Math.floor(ago / 3600)} h ago`;
  return `${Math.floor(ago / 86400)} d ago`;
}

/** `38 min left`, `1 h 5 min left`. */
export function leftLabel(seconds: number | undefined): string | undefined {
  if (seconds === undefined || !Number.isFinite(seconds) || seconds < 0) return undefined;
  const total = Math.max(1, Math.round(seconds / 60));
  const hours = Math.floor(total / 60);
  const minutes = total % 60;
  return hours > 0 ? `${hours} h ${minutes} min left` : `${minutes} min left`;
}

export function lastSeenLabel(lastSeenAt: number | null, online: boolean, nowS: number): string {
  if (lastSeenAt === null) return 'Never seen';
  const ago = Math.max(0, nowS - lastSeenAt);
  if (online && ago < 60) return 'Last seen just now';
  if (ago < 60) return 'Last seen under a minute ago';
  return `Last seen ${agoLabel(lastSeenAt, nowS)}`;
}

/**
 * The approval mode in plain words, with the tray's tick where it matters:
 * auto-approve works only when the PC allows it (safety-policy.md "Approval modes").
 */
export function approvalLabel(mode: ApprovalModeValue | null, pc: boolean | null): string {
  if (mode === null) return 'Not known yet';
  if (mode !== 'auto_approve') return 'Always ask me';
  return pc === false ? 'Auto-approve, but off on the PC' : 'Auto-approve';
}

export function stripItem(
  printer: PrinterRecord,
  device: DeviceRecord | undefined,
  settings: PrinterSettingsDoc | undefined,
  nowS: number,
): StripItem {
  const online = device?.online ?? false;
  const { label, tone } = stateOf(printer.state, online);
  // The printer's own time: with the PC online and the printer unplugged,
  // the PC's time would say "just now" (app-ui.md, "Printers").
  const lastSeenAt = printer.seen_at ?? device?.last_seen_at ?? null;
  const printerOnline = online && !!printer.state && printer.state.kind !== 'offline';
  const approvalMode = settings?.resolved.approval_mode ?? null;
  const pc = settings?.local?.allow_auto_approve ?? printer.local_settings?.allow_auto_approve ?? null;
  const t = printer.telemetry;
  const progress = t?.progress_pct;
  const running = printer.state?.kind === 'printing' || printer.state?.kind === 'paused';
  const { word, mark } = chipStatus(printer.state, online, t);
  return {
    printerId: printer.printer_id,
    name: printer.name,
    stateLabel: label,
    tone,
    progressPct: typeof progress === 'number' ? Math.max(0, Math.min(100, progress)) : undefined,
    etaS: running && typeof t?.eta_s === 'number' ? t.eta_s : undefined,
    layer: running && typeof t?.layer === 'number' ? t.layer : undefined,
    temps: printerOnline ? tempsOf(t) : lastReadingOf(t, lastSeenAt, nowS),
    nozzle: printerOnline ? readingOf(t, 'nozzle') : undefined,
    bed: printerOnline ? readingOf(t, 'bed') : undefined,
    lastSeenAt,
    lastSeenLabel: lastSeenLabel(lastSeenAt, printerOnline, nowS),
    online: printerOnline,
    approvalMode,
    pcAllowsAutoApprove: pc,
    approvalLabel: approvalLabel(approvalMode, pc),
    word,
    mark,
    active: isActive(printer.state, t),
  };
}

export interface Fleet {
  /** The printers as the API lists them (oldest first). */
  printers: PrinterRecord[];
  items: StripItem[];
  /** Printers reached over the network (they may need an access code). */
  networkPrinterIds: Set<string>;
  /** Each printer's settings, where the read succeeded (the page's approval mode and profile). */
  settings: Map<string, PrinterSettingsDoc>;
}

/** What the fleet's load reads. */
export type FleetReader = Pick<RefabApi, 'listPrinters' | 'listDevices' | 'getPrinterSettings'>;

/** Loads the printers from the API: printers, their bridge, and each printer's settings. */
export async function loadFleet(client: FleetReader, nowS: number): Promise<Fleet> {
  const [printers, devices] = await Promise.all([client.listPrinters(), client.listDevices()]);
  const settings = await Promise.all(
    printers.map(p => client.getPrinterSettings(p.printer_id).catch(() => undefined)),
  );
  const byId = new Map(devices.map(d => [d.device_id, d]));
  return {
    printers,
    items: printers.map((p, i) => stripItem(p, byId.get(p.device_id), settings[i], nowS)),
    networkPrinterIds: new Set(printers.filter(p => p.connection.kind === 'network').map(p => p.printer_id)),
    settings: new Map(printers.flatMap((p, i) => (settings[i] ? [[p.printer_id, settings[i]] as const] : []))),
  };
}
