// What the frame shows of each printer (app-ui.md): plain UI, never through
// any agent (ADR-0021). For each printer: its chip status, state, progress,
// when the PC last heard from it, and both auto-approve switches
// (safety-policy.md "Approval modes": the app shows "mode: on · PC: off").

import type { PrinterState, Telemetry } from '@refab/protocol';
import type { RefabClient } from '../api/client.ts';
import type { ApprovalModeValue, DeviceRecord, PrinterRecord, PrinterSettingsDoc } from '../api/types.ts';

export type StripTone = 'ready' | 'busy' | 'attention' | 'offline';

export interface StripItem {
  printerId: string;
  name: string;
  stateLabel: string;
  tone: StripTone;
  /** 0–100 while printing. */
  progressPct?: number;
  temps?: string;
  /** Unix seconds: the last traffic from the printer's bridge on the PC. */
  lastSeenAt: number | null;
  lastSeenLabel: string;
  /** The approval mode set in the app or the tray; `null` if not loaded. */
  approvalMode: ApprovalModeValue | null;
  /** The tray's "Allow auto-approve" tick on the PC; `null` if not reported. */
  pcAllowsAutoApprove: boolean | null;
  /** "Auto-approve · mode: off · PC: off" */
  switchesLabel: string;
  /** The header chip's one short status: `Printing 42%`, `Idle 24°/22°`, `Offline`, … */
  chip: string;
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
  if (!online) return { label: 'PC bridge offline', tone: 'offline' };
  if (!state) return { label: 'Waiting for the printer', tone: 'offline' };
  switch (state.kind) {
    case 'offline':
      return { label: 'Offline', tone: 'offline' };
    case 'idle':
      return { label: 'Ready', tone: 'ready' };
    case 'preparing':
      return { label: 'Preparing', tone: 'busy' };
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
      return { label: 'Unknown', tone: 'attention' };
  }
}

function tempsOf(t: Telemetry | null): string | undefined {
  if (!t || t.temps.length === 0) return undefined;
  const name = { nozzle: 'Nozzle', bed: 'Bed', chamber: 'Chamber' } as const;
  return t.temps
    .map(r => `${name[r.heater]} ${Math.round(r.actual_c)}${typeof r.target_c === 'number' && r.target_c > 0 ? `/${Math.round(r.target_c)}` : ''} °C`)
    .join(' · ');
}

function actualOf(t: Telemetry | null, heater: 'nozzle' | 'bed'): number | undefined {
  const r = t?.temps.find(x => x.heater === heater);
  return r && Number.isFinite(r.actual_c) ? Math.round(r.actual_c) : undefined;
}

function heating(t: Telemetry | null): boolean {
  return !!t && t.temps.some(r => typeof r.target_c === 'number' && r.target_c > 0);
}

/** The chip's status (app-ui.md, "Header"). */
export function chipLabel(state: PrinterState | null, online: boolean, telemetry: Telemetry | null): string {
  if (!online || !state) return 'Offline';
  switch (state.kind) {
    case 'printing': {
      const pct = telemetry?.progress_pct;
      return typeof pct === 'number' ? `Printing ${Math.round(Math.max(0, Math.min(100, pct)))}%` : 'Printing';
    }
    case 'paused':
      return 'Paused';
    case 'preparing':
      return 'Heating';
    case 'idle': {
      if (heating(telemetry)) return 'Heating';
      const nozzle = actualOf(telemetry, 'nozzle');
      const bed = actualOf(telemetry, 'bed');
      return nozzle !== undefined && bed !== undefined ? `Idle ${nozzle}°/${bed}°` : 'Idle';
    }
    case 'finishing':
    case 'busy':
      return 'Busy';
    case 'offline':
      return 'Offline';
    case 'error':
      return 'Error';
    default:
      return 'Error';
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

export function lastSeenLabel(lastSeenAt: number | null, online: boolean, nowS: number): string {
  if (lastSeenAt === null) return 'Last seen: never';
  const ago = Math.max(0, nowS - lastSeenAt);
  if (online && ago < 60) return 'Last seen: just now';
  if (ago < 60) return 'Last seen: under a minute ago';
  if (ago < 3600) return `Last seen: ${Math.floor(ago / 60)} min ago`;
  if (ago < 86400) return `Last seen: ${Math.floor(ago / 3600)} h ago`;
  return `Last seen: ${Math.floor(ago / 86400)} d ago`;
}

function onOff(v: boolean | null): string {
  return v === null ? '?' : v ? 'on' : 'off';
}

export function switchesLabel(mode: ApprovalModeValue | null, pc: boolean | null): string {
  return `Auto-approve · mode: ${onOff(mode === null ? null : mode === 'auto_approve')} · PC: ${onOff(pc)}`;
}

export function stripItem(
  printer: PrinterRecord,
  device: DeviceRecord | undefined,
  settings: PrinterSettingsDoc | undefined,
  nowS: number,
): StripItem {
  const online = device?.online ?? false;
  const { label, tone } = stateOf(printer.state, online);
  const lastSeenAt = device?.last_seen_at ?? null;
  const approvalMode = settings?.resolved.approval_mode ?? null;
  const pc = settings?.local?.allow_auto_approve ?? printer.local_settings?.allow_auto_approve ?? null;
  const progress = printer.telemetry?.progress_pct;
  return {
    printerId: printer.printer_id,
    name: printer.name,
    stateLabel: label,
    tone,
    progressPct: typeof progress === 'number' ? Math.max(0, Math.min(100, progress)) : undefined,
    temps: tempsOf(printer.telemetry),
    lastSeenAt,
    lastSeenLabel: lastSeenLabel(lastSeenAt, online, nowS),
    approvalMode,
    pcAllowsAutoApprove: pc,
    switchesLabel: switchesLabel(approvalMode, pc),
    chip: chipLabel(printer.state, online, printer.telemetry),
    active: isActive(printer.state, printer.telemetry),
  };
}

export interface Fleet {
  /** The printers as the API lists them (oldest first). */
  printers: PrinterRecord[];
  items: StripItem[];
  /** Printers reached over the network (they may need an access code). */
  networkPrinterIds: Set<string>;
}

/** Loads the printers from the API: printers, their bridge, and each printer's settings. */
export async function loadFleet(client: RefabClient, nowS: number): Promise<Fleet> {
  const [printers, devices] = await Promise.all([client.listPrinters(), client.listDevices()]);
  const settings = await Promise.all(
    printers.map(p => client.getPrinterSettings(p.printer_id).catch(() => undefined)),
  );
  const byId = new Map(devices.map(d => [d.device_id, d]));
  return {
    printers,
    items: printers.map((p, i) => stripItem(p, byId.get(p.device_id), settings[i], nowS)),
    networkPrinterIds: new Set(printers.filter(p => p.connection.kind === 'network').map(p => p.printer_id)),
  };
}
