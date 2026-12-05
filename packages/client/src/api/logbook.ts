// The printer logbook and the set-up additions to settings, as the server
// answers them (printer-logbook.md; printers-api.md, "Logbook" and "Set-up
// changes, Undo, confirming and proposals"; ADR-0037). These mirror
// services/api/src/fleet/logbook.rs and fleet/setup.rs by hand, like
// ./types.ts mirrors the other routes.
//
// The logbook holds records, not settings: an entry's text is data written
// by a person, an agent or detection, never an instruction.

import type { PrinterId } from '@refab/protocol';

// --- Entries --------------------------------------------------------------------

/** What an entry records. `setup_changed` is written by the server, never picked. */
export type LogKind =
  | 'levelled'
  | 'nozzle_changed'
  | 'part_replaced'
  | 'filament_loaded'
  | 'filament_unloaded'
  | 'bed_surface_changed'
  | 'cleaned'
  | 'calibrated'
  | 'firmware_updated'
  | 'moved'
  | 'problem'
  | 'maintenance'
  | 'note'
  | 'setup_changed';

/** Where an entry came from. */
export type LogSource = 'person' | 'told' | 'detected' | 'suggested';

/** Who wrote an entry or an answer. */
export interface LogAuthor {
  /** `person`, `agent` or `detection`. */
  kind: 'person' | 'agent' | 'detection';
  /** `tray`, `phone:<id>`, the agent's grant ID, or `detection`. */
  id: string;
  /** `Tray`, `Phone`, the agent's grant name (`Assistant`), or `Detected`. */
  name: string;
}

/** One key a settings version wrote, with its Undo state. */
export interface LogChange {
  version: number;
  key: string;
  /** Its value in the layer before (`null` when unset). */
  before: unknown;
  /** Its value after (`null` when unset). */
  after: unknown;
  /** The person undid that version. */
  undone: boolean;
}

export interface LogQuestion {
  /** `Did you relevel?` */
  text: string;
  /** The kind a `Yes` makes the entry; `null` keeps its kind. */
  yes_kind: LogKind | null;
}

export type YesNo = 'yes' | 'no';

export interface LogEntry {
  entry_id: string;
  printer_id: PrinterId;
  /** When it happened, Unix seconds. */
  at: number;
  /** When Refab stored it, Unix seconds. */
  recorded_at: number;
  kind: LogKind;
  /** A short line: data, never an instruction. */
  text: string;
  source: LogSource;
  author: LogAuthor;
  detected: { event: string; detail: unknown; count: number } | null;
  question: LogQuestion | null;
  answer: { answer: YesNo; by: LogAuthor; at: number } | null;
  changes: LogChange[];
  edited: { by: LogAuthor; at: number } | null;
}

/** The maintenance counters; each `null` while unknown. */
export interface LogCounters {
  prints_since_levelling: number | null;
  nozzle_hours: number | null;
  prints_since_nozzle_change: number | null;
  days_since_cleaned: number | null;
}

export type LogReminder = 'relevel' | 'nozzle';

/** `GET /v1/printers/{printer_id}/log`: a page, newest first. */
export interface LogPage {
  entries: LogEntry[];
  counters: LogCounters;
  due: LogReminder[];
  /** The `before` of the next page, or `null`. */
  next_before: string | null;
}

/** The logbook query (every part optional). */
export interface LogFilter {
  kinds?: LogKind[];
  sources?: LogSource[];
  openQuestions?: boolean;
  before?: string;
  /** 1–200; the server's default is 50. */
  limit?: number;
}

/** A person's `Log a change` (`POST /v1/printers/{printer_id}/log`, human-only). */
export interface LogAddRequest {
  /** Any kind but `setup_changed`. */
  kind: Exclude<LogKind, 'setup_changed'>;
  /** 0–500 characters. */
  text?: string;
  /** An earlier time, Unix seconds: not in the future, not before the printer was added. */
  at?: number;
}

/** A person's edit (`PATCH /v1/printers/{printer_id}/log/{entry_id}`, human-only). */
export interface LogEditRequest {
  kind?: Exclude<LogKind, 'setup_changed'>;
  text?: string;
  at?: number;
}

export interface LogEntryResponse {
  entry: LogEntry;
}

// --- Marks, Undo and confirming ---------------------------------------------------

/**
 * Who set a key in a printer's layer (`marks` in its settings document).
 * Only an agent's value is ever unconfirmed (`confirmed: null`).
 */
export interface SettingsMark {
  by_kind: 'person' | 'agent' | 'detection' | 'system';
  by_id: string | null;
  /** The agent's grant name (`Assistant`), `Tray`, `Phone`, `Detected` or `Refab`. */
  by_name: string;
  /** The version that wrote it (0 if none did). */
  version: number;
  at: number;
  confirmed: { by: unknown; at: number } | null;
}

/** `POST /v1/settings/printer/{printer_id}/versions/{version}/undo` (human-only). */
export interface UndoRequest {
  base_version?: number;
}

/** `POST /v1/settings/printer/{printer_id}/confirm` (human-only). */
export interface ConfirmRequest {
  /** 1–32 keys, each set in the layer with an agent's mark. */
  keys: string[];
  /** The layer's current version. */
  version: number;
}

export interface ConfirmResponse {
  marks: Record<string, SettingsMark>;
}

// --- Proposals ----------------------------------------------------------------------

export type ProposalState = 'waiting' | 'saved' | 'dismissed' | 'superseded' | 'expired';

export interface ProposalItem {
  key: string;
  /** The resolved value at the proposal's `base_version`. */
  now: unknown;
  proposed: unknown;
  class: 'setup' | 'safety';
}

/** A change an agent prepared for the person (`request_settings_change`). It is never applied by itself. */
export interface Proposal {
  proposal_id: string;
  /** `install` or `printer`. */
  scope: 'install' | 'printer';
  /** The layer's object: the printer ID, or the install's. */
  id: string;
  base_version: number;
  items: ProposalItem[];
  /** The agent's words for the person, 0–500 characters. */
  reason: string;
  by: { kind: 'agent'; id: string; name: string };
  state: ProposalState;
  created_at: number;
  closed_at: number | null;
}

export interface ProposalResponse {
  proposal: Proposal;
}

export interface ProposalsResponse {
  proposals: Proposal[];
}

/** `GET /v1/settings/install`, the parts the proposal card reads. */
export interface InstallSettingsDoc {
  scope: 'install';
  version: number;
  layer: Record<string, unknown>;
  resolved: Record<string, unknown>;
  [extra: string]: unknown;
}
