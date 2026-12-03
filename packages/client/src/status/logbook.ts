// The printer logbook in plain words (app-ui.md, "Printers and the printer
// page", part 6; printer-logbook.md; ADR-0037), shared by the phone and the
// Windows window. Pure: it turns what the API answers into the lines a
// person reads, and the agent's marks on profile values into their source
// words. It decides no safety rule and sends nothing.

import { PROVIDER_CHOICES } from '../assistant/settings.ts';
import type { LogChange, LogEntry, LogKind, LogPage, LogSource, Proposal, ProposalItem, ProposalState, SettingsMark } from '../api/logbook.ts';
import { agoLabel } from './strip.ts';

/** Every kind in the person's words. */
export const KIND_WORDS: Readonly<Record<LogKind, string>> = {
  levelled: 'Levelled',
  nozzle_changed: 'Nozzle changed',
  part_replaced: 'Hotend or part replaced',
  filament_loaded: 'Filament loaded',
  filament_unloaded: 'Filament unloaded',
  bed_surface_changed: 'Bed surface changed',
  cleaned: 'Cleaned',
  calibrated: 'Calibrated',
  firmware_updated: 'Firmware updated',
  moved: 'Moved',
  problem: 'Problem',
  maintenance: 'Maintenance',
  note: 'Note',
  setup_changed: 'Set-up changed',
};

/** The kinds a person picks in `Log a change`, in the spec's order (every kind but `setup_changed`). */
export const PICKABLE_KINDS: readonly Exclude<LogKind, 'setup_changed'>[] = [
  'levelled',
  'nozzle_changed',
  'part_replaced',
  'filament_loaded',
  'filament_unloaded',
  'bed_surface_changed',
  'cleaned',
  'calibrated',
  'firmware_updated',
  'moved',
  'problem',
  'maintenance',
  'note',
];

/** The sources a person filters by, in plain words. */
export const SOURCE_FILTER_WORDS: Readonly<Record<LogSource, string>> = {
  person: 'You',
  told: 'Told an agent',
  detected: 'Detected',
  suggested: 'Suggested',
};

/** The Refab Assistant's grant name. */
export const ASSISTANT_NAME = 'Assistant';

function agentName(name: string): string {
  return name === ASSISTANT_NAME ? 'the Assistant' : name;
}

/** An entry's source in plain words (printer-logbook.md, "Sources"). */
export function entrySourceWords(entry: Pick<LogEntry, 'source' | 'author'>): string {
  switch (entry.source) {
    case 'person':
      return 'You';
    case 'told':
      return `You, told ${agentName(entry.author.name)}`;
    case 'detected':
      return 'Detected';
    case 'suggested':
      return entry.author.name === ASSISTANT_NAME ? 'The Assistant thinks' : `${entry.author.name} thinks`;
  }
}

/** Unanswered questions older than this stop being shown as questions. */
export const QUESTION_DAYS = 30;

/** The entry's open `Did you…?` question, if it still shows: asked, not answered, at most 30 days old. */
export function openQuestion(entry: LogEntry, nowS: number): string | undefined {
  if (!entry.question || entry.answer) return undefined;
  if (nowS - entry.recorded_at > QUESTION_DAYS * 86400) return undefined;
  return entry.question.text;
}

// --- Values and keys ------------------------------------------------------------------

/** Plain names of the keys a change or a proposal names; anything else is said from its last part. */
export const KEY_WORDS: Readonly<Record<string, string>> = {
  'identity.name': 'Name',
  'identity.location': 'Location',
  'identity.notes': 'Notes',
  'identity.make': 'Make',
  'identity.model': 'Model',
  'machine.build_volume_mm': 'Bed size',
  'machine.nozzle_diameter_mm': 'Nozzle',
  'machine.nozzle_material': 'Nozzle material',
  'machine.extruder': 'Extruder',
  'machine.hotend': 'Hotend',
  'machine.leveling': 'Bed levelling',
  'machine.heated_bed': 'Heated bed',
  'machine.bed_surface': 'Bed surface',
  'machine.max_nozzle_c': 'Hottest nozzle',
  'machine.max_bed_c': 'Hottest bed',
  'machine.max_speed_mm_s': 'Top speed',
  'machine.max_accel_mm_s2': 'Top acceleration',
  'machine.catalog_profile': 'Model profile',
  'machine.loaded_material': 'Loaded material',
  approval_mode: 'Before each print',
  'safety.max_nozzle_c': 'Hottest nozzle allowed',
  'safety.max_bed_c': 'Hottest bed allowed',
  'safety.require_bed_clear': 'Bed-clear check',
  'maintenance.relevel_every_prints': 'Relevel every',
  'maintenance.nozzle_hours_reminder': 'Nozzle check every',
  'maintenance.prints_since_relevel': 'Prints since levelling',
  'maintenance.nozzle_hours': 'Nozzle hours',
  // The Assistant's settings (ADR-0038), as Settings → Assistant names them.
  'assistant.provider': 'Model provider',
  'assistant.base_url': 'Address',
  'assistant.model': 'Model',
  'assistant.monthly_cap_tokens': 'Monthly limit',
  'assistant.retention_days': 'Keep chat for',
};

/** A key's plain name: from the table, else its last part in words (`max_speed_mm_s` → `Max speed`). */
export function keyWords(key: string): string {
  const known = KEY_WORDS[key];
  if (known) return known;
  const last = key.split('.').at(-1) ?? key;
  const words = last
    .split('_')
    .filter(w => !['mm', 'c', 's', 's2', 'pct'].includes(w))
    .join(' ');
  const text = words.length > 0 ? words : last.replace(/_/g, ' ');
  return text.charAt(0).toUpperCase() + text.slice(1);
}

/** The unit a key's numbers are in. */
function unitOf(key: string): string {
  if (key.endsWith('_mm_s2')) return ' mm/s²';
  if (key.endsWith('_mm_s')) return ' mm/s';
  if (key.endsWith('_mm')) return ' mm';
  if (key.endsWith('_c')) return '°';
  if (key.endsWith('_hours') || key.endsWith('_hours_reminder')) return ' h';
  if (key.endsWith('_prints')) return ' prints';
  if (key.endsWith('_tokens')) return ' tokens';
  if (key.endsWith('_days')) return ' days';
  return '';
}

const VALUE_WORDS: Readonly<Record<string, string>> = {
  always_ask: 'Always ask me',
  auto_approve: 'Auto-approve',
  none: 'None',
  manual: 'By hand',
  abl: 'Probe',
  mesh: 'Mesh',
  direct: 'Direct drive',
  bowden: 'Bowden',
  brass: 'Brass',
  hardened_steel: 'Hardened steel',
  stainless_steel: 'Stainless steel',
  ruby: 'Ruby',
  tungsten_carbide: 'Tungsten carbide',
  copper: 'Copper',
};

/** A value in plain words, with its key's unit: `0.6 mm`, `Hardened steel`, `On`, `Not set`. */
export function valueWords(key: string, value: unknown): string {
  if (value === null || value === undefined) return 'Not set';
  if (key === 'assistant.provider') {
    const choice = PROVIDER_CHOICES.find(c => c.provider === value);
    if (choice) return choice.label;
  }
  if (typeof value === 'boolean') return value ? 'On' : 'Off';
  if (typeof value === 'number') return `${value}${unitOf(key)}`;
  if (typeof value === 'string') {
    const known = VALUE_WORDS[value];
    if (known) return known;
    // A machine word (`hardened_steel`) in plain words; free text stays as typed.
    return /^[a-z0-9]+(_[a-z0-9]+)+$/.test(value) ? value.replace(/_/g, ' ').replace(/^./, c => c.toUpperCase()) : value;
  }
  if (typeof value === 'object' && !Array.isArray(value)) {
    const o = value as Record<string, unknown>;
    if (typeof o.x === 'number' && typeof o.y === 'number' && typeof o.z === 'number') return `${o.x} × ${o.y} × ${o.z} mm`;
    if (typeof o.name === 'string') return o.name;
  }
  return 'Changed';
}

/** One change of an entry: `Nozzle 0.4 → 0.6 mm` (one unit at the end when both sides are numbers). */
export function changeWords(change: Pick<LogChange, 'key' | 'before' | 'after'>): string {
  const name = keyWords(change.key);
  if (typeof change.before === 'number' && typeof change.after === 'number') {
    return `${name} ${change.before} → ${valueWords(change.key, change.after)}`;
  }
  return `${name} ${valueWords(change.key, change.before)} → ${valueWords(change.key, change.after)}`;
}

/** An entry's changes grouped by the version that made them, oldest first: one Undo per version. */
export function changesByVersion(entry: Pick<LogEntry, 'changes'>): { version: number; undone: boolean; lines: string[] }[] {
  const out = new Map<number, { version: number; undone: boolean; lines: string[] }>();
  for (const c of entry.changes) {
    const group = out.get(c.version) ?? { version: c.version, undone: c.undone, lines: [] };
    group.lines.push(changeWords(c));
    group.undone = group.undone || c.undone;
    out.set(c.version, group);
  }
  return [...out.values()].sort((a, b) => a.version - b.version);
}

// --- The logbook part of the printer page ----------------------------------------------

/** One line of the page's logbook. */
export interface LogLine {
  entryId: string;
  /** `Nozzle changed`. */
  kind: string;
  /** The entry's short text, or nothing. */
  text?: string;
  /** `2 h ago · You, told the Assistant`. */
  meta: string;
  /** The open question (`Did you relevel?`). */
  question?: string;
  /** The changes, by version, each with Undo while not undone. */
  changes: { version: number; undone: boolean; lines: string[] }[];
}

export function logLine(entry: LogEntry, nowS: number): LogLine {
  const detectedTimes = entry.detected && entry.detected.count > 1 ? `seen ${entry.detected.count} times` : undefined;
  return {
    entryId: entry.entry_id,
    kind: KIND_WORDS[entry.kind] ?? 'Note',
    text: entry.text.trim().length > 0 ? entry.text : undefined,
    meta: [agoLabel(entry.at, nowS), entrySourceWords(entry), detectedTimes].filter(Boolean).join(' · '),
    question: openQuestion(entry, nowS),
    changes: changesByVersion(entry),
  };
}

/** The reminders due, first on the page: `Relevel due · 52 prints`, `Nozzle check due · 210 h`. */
export function dueLines(page: Pick<LogPage, 'due' | 'counters'>): string[] {
  return page.due.map(d => {
    if (d === 'relevel') {
      const n = page.counters.prints_since_levelling;
      return n !== null ? `Relevel due · ${n} ${n === 1 ? 'print' : 'prints'}` : 'Relevel due';
    }
    const hours = page.counters.nozzle_hours;
    return hours !== null ? `Nozzle check due · ${Math.round(hours)} h` : 'Nozzle check due';
  });
}

/** How many entries the printer page shows. */
export const PAGE_ENTRIES = 5;

/** Whether deleting this entry should ask first: it lists changes not undone. */
export function deleteAsksFirst(entry: Pick<LogEntry, 'changes'>): boolean {
  return entry.changes.some(c => !c.undone);
}

// --- Source marks on profile values -------------------------------------------------------

/** Where an agent's mark on a value leaves it. */
export type AgentMark = { kind: 'told'; name: string; version: number; at: number } | { kind: 'checked' };

/**
 * An agent's mark on a key, if the key was last set by an agent: `told`
 * while no person confirmed it, `checked` once one did. `undefined` for a
 * value a person, detection or the system wrote.
 */
export function agentMark(marks: Record<string, SettingsMark> | undefined, key: string): AgentMark | undefined {
  const m = marks?.[key];
  if (!m || m.by_kind !== 'agent') return undefined;
  return m.confirmed ? { kind: 'checked' } : { kind: 'told', name: m.by_name, version: m.version, at: m.at };
}

/** `Told the Assistant`, `Told Claude Desktop`, `Checked by you`. */
export function agentMarkWords(mark: AgentMark): string {
  return mark.kind === 'checked' ? 'Checked by you' : `Told ${agentName(mark.name)}`;
}

/** The keys an agent set and no person has checked yet. */
export function unconfirmedAgentKeys(marks: Record<string, SettingsMark> | undefined, keys: readonly string[]): string[] {
  return keys.filter(k => agentMark(marks, k)?.kind === 'told');
}

/** The keys the policy relies on for a start, which a person confirms under auto-approve (safety-policy.md, "Setting classes"). */
export const POLICY_SETUP_KEYS: readonly string[] = ['machine.nozzle_diameter_mm', 'machine.nozzle_material', 'machine.loaded_material'];

// --- Proposals ------------------------------------------------------------------------------

/** A proposal that is no longer waiting, in one line. */
export const PROPOSAL_OUTCOME_WORDS: Readonly<Record<Exclude<ProposalState, 'waiting'>, string>> = {
  saved: 'Saved',
  dismissed: 'Not now',
  superseded: 'Replaced by a newer one',
  expired: 'Expired',
};

/** Who suggested it: `Suggested by the Assistant`, `Suggested by Claude Desktop`. */
export function proposalByWords(proposal: Pick<Proposal, 'by'>): string {
  return `Suggested by ${agentName(proposal.by.name)}`;
}

/** The reason, labelled as the agent's words: `The Assistant: "…"`. */
export function proposalReasonWords(proposal: Pick<Proposal, 'by' | 'reason'>): string | undefined {
  const reason = proposal.reason.trim();
  if (reason.length === 0) return undefined;
  const who = proposal.by.name === ASSISTANT_NAME ? 'The Assistant' : proposal.by.name;
  return `${who}: “${reason}”`;
}

/** Whether a proposed item turns on auto-approve (the card then asks for the standing bed-clear acknowledgment). */
export function turnsOnAutoApprove(items: readonly Pick<ProposalItem, 'key' | 'proposed'>[]): boolean {
  return items.some(i => i.key === 'approval_mode' && i.proposed === 'auto_approve');
}

/** A resolved settings view's value at a flat dotted key (`safety.max_nozzle_c`). */
export function resolvedAt(resolved: Record<string, unknown>, key: string): unknown {
  if (key in resolved) return resolved[key];
  let at: unknown = resolved;
  for (const part of key.split('.')) {
    if (at === null || typeof at !== 'object') return null;
    at = (at as Record<string, unknown>)[part];
  }
  return at === undefined ? null : at;
}
