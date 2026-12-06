// A printer's profile in plain words (app-ui.md, "This printer" and "The
// profile form"; printers-api.md, "Printer profile"; ADR-0033), shared by the
// phone and the Windows window. Pure: it reads the effective profile the
// server answers (`GET /v1/printers/{printer_id}/profile`), each value with
// its source, and builds the one settings change the person's profile form
// saves. It never decides a safety rule: the server and the bridge check
// every value, and a catalog value never becomes a cap unless the person
// saves it as theirs.

import type {
  BuildVolume,
  ChangeRequest,
  Extruder,
  Leveling,
  PrinterProfile,
  PrinterRecord,
  ProfileSourceKind,
} from '../api/types.ts';
import type { SettingsMark } from '../api/logbook.ts';
import { agentMark, agentMarkWords } from './logbook.ts';
import type { AgentMark } from './logbook.ts';

/** Where a value comes from, as the API names it. */
export type ProfileSource = ProfileSourceKind;

/** The source marks in plain words (app-ui.md, "Plain words, not system words"). */
export const SOURCE_WORDS: Readonly<Record<ProfileSource, string>> = {
  detected: 'From printer',
  catalog: 'Usual for this model',
  person: 'Set by you',
};

/** One row of `This printer` or of Add printer's `Is this right?`. */
export interface ProfileFact {
  id: string;
  label: string;
  value: string;
  source?: ProfileSource;
  /**
   * The person's layer holds an agent's value here (ADR-0037): `Told the
   * Assistant` until a person checks it, then `Checked by you`. Only on
   * `This printer`, from the settings document's marks.
   */
  agent?: AgentMark;
  /** The `machine.*` keys an agent set that the row shows (for Undo and `Is this right?`). */
  keys?: string[];
}

/** A row's source mark in plain words: the agent's mark when it has one, else its source. */
export function factSourceWords(fact: Pick<ProfileFact, 'source' | 'agent'>): string | undefined {
  if (fact.agent) return agentMarkWords(fact.agent);
  return fact.source ? SOURCE_WORDS[fact.source] : undefined;
}

export const LEVELING_WORDS: Readonly<Record<Leveling, string>> = {
  none: 'None',
  manual: 'By hand',
  abl: 'Probe',
  mesh: 'Mesh',
};

export const EXTRUDER_WORDS: Readonly<Record<Extruder, string>> = {
  direct: 'Direct drive',
  bowden: 'Bowden',
};

// --- The catalog -----------------------------------------------------------------

/** A catalog profile's values (the `machine.*` facts it knows). */
export interface CatalogValues {
  build_volume_mm?: BuildVolume;
  nozzle_diameter_mm?: number;
  nozzle_material?: string;
  extruder?: Extruder;
  heated_bed?: boolean;
  max_nozzle_c?: number;
  max_bed_c?: number;
  leveling?: Leveling;
  max_speed_mm_s?: number;
  max_accel_mm_s2?: number;
}

/**
 * One catalog profile (printers-api.md, "Printer profile", "The catalog").
 * The catalog lives in the app; this is its shape.
 */
export interface CatalogProfile {
  /** `creality_ender_3`. */
  id: string;
  /** `Creality Ender 3 (stock firmware)`. */
  label: string;
  make: string;
  model: string;
  /** Names a printer may report for this model; compared word by word, without case, spaces and dashes. */
  match: readonly string[];
  values: CatalogValues;
}

/** A text's words for matching: lower case, letters and digits apart (`Ender-3V2` is `ender 3 v 2`). */
export function catalogWords(text: string): string[] {
  return text.toLowerCase().match(/[a-z]+|[0-9]+/g) ?? [];
}

/** Do `phrase`'s words appear in a row in `words`? */
function holds(words: readonly string[], phrase: readonly string[]): boolean {
  if (phrase.length === 0 || phrase.length > words.length) return false;
  for (let i = 0; i + phrase.length <= words.length; i++) {
    if (phrase.every((w, j) => words[i + j] === w)) return true;
  }
  return false;
}

/**
 * The catalog profile a printer matches (printers-api.md, "Matching a
 * printer to the catalog"): one of `hints` (its machine type, firmware,
 * model or name) holds the profile's phrase, and the longest phrase that
 * matches wins (most words, then most letters), so `Ender-3 V2` is the
 * Ender 3 V2, never the Ender 3. `undefined` when nothing matches.
 */
export function matchCatalog(catalog: readonly CatalogProfile[], hints: readonly (string | null | undefined)[]): CatalogProfile | undefined {
  const said = hints.filter((t): t is string => typeof t === 'string' && t.length > 0).map(catalogWords);
  let best: { entry: CatalogProfile; words: number; letters: number } | undefined;
  for (const entry of catalog) {
    for (const m of entry.match) {
      const phrase = catalogWords(m);
      if (!said.some(words => holds(words, phrase))) continue;
      const letters = phrase.join('').length;
      if (!best || phrase.length > best.words || (phrase.length === best.words && letters > best.letters)) {
        best = { entry, words: phrase.length, letters };
      }
    }
  }
  return best?.entry;
}

/** What a printer says about itself that can name its model: its name, its machine type (M115's `MACHINE_TYPE`) and its firmware. */
export function catalogHints(printerName: string | undefined, profile: PrinterProfile | undefined): string[] {
  return [printerName, profile?.values.machine_type?.value, profile?.values.firmware.value].filter((t): t is string => typeof t === 'string' && t.length > 0);
}

/**
 * The one settings change that saves catalog profile `entry` for a printer
 * whose profile is `profile` (or none read yet): the same change the
 * profile form saves when the person picks `entry` and changes nothing
 * else (`profileChange`), so the phone and the window save a pick alike.
 */
export function catalogChange(entry: CatalogProfile, catalog: readonly CatalogProfile[], profile: PrinterProfile | undefined, printerId: string): ChangeRequest {
  const known = profile ?? emptyProfile(printerId);
  const form = chooseCatalog(prefillProfileForm(known, catalog, []), catalog, entry.id);
  return profileChange(form, known, catalog);
}

function emptyProfile(printerId: string): PrinterProfile {
  const none = { value: null, source: null };
  return {
    printer_id: printerId as PrinterProfile['printer_id'],
    // Nothing read yet: only a layer nothing has changed is at version 0.
    version: 0,
    catalog_profile: null,
    values: {
      build_volume_mm: none,
      nozzle_diameter_mm: none,
      nozzle_material: none,
      extruder: none,
      leveling: none,
      mesh_saved: none,
      heated_bed: none,
      probe_offset_mm: none,
      max_nozzle_c: none,
      max_bed_c: none,
      max_speed_mm_s: none,
      max_accel_mm_s2: none,
      firmware: none,
      machine_type: none,
    },
    temperature_caps: { nozzle_c: null, bed_c: null },
  };
}

// --- The form --------------------------------------------------------------------

/** The form's fields, each a `machine.*` key (app-ui.md, "The profile form"). */
export const FORM_FIELDS = ['build_volume_mm', 'nozzle_diameter_mm', 'nozzle_material', 'leveling', 'extruder', 'max_nozzle_c', 'max_bed_c'] as const;

export type FormField = (typeof FORM_FIELDS)[number];

export interface FormValues {
  build_volume_mm: BuildVolume;
  nozzle_diameter_mm: number;
  nozzle_material: string;
  leveling: Leveling;
  extruder: Extruder;
  max_nozzle_c: number;
  max_bed_c: number;
}

export interface FormEntry<K extends FormField = FormField> {
  value: FormValues[K] | null;
  source: ProfileSource | null;
  /** The person typed or picked it in this form. */
  edited: boolean;
}

export interface ProfileForm {
  /** The chosen catalog profile, or `null` for `None of these`. */
  catalogId: string | null;
  fields: { [K in FormField]: FormEntry<K> };
}

function catalogValue<K extends FormField>(entry: CatalogProfile | undefined, field: K): FormValues[K] | undefined {
  return entry?.values[field] as FormValues[K] | undefined;
}

/** A field as the profile has it, else from the catalog profile, else unknown. */
function fill<K extends FormField>(profile: PrinterProfile, entry: CatalogProfile | undefined, field: K): FormEntry<K> {
  const v = profile.values[field];
  // The person's, the printer's, or what the catalog profile picked before said (as the server recorded it).
  if (v.value !== null && v.source !== null) return { value: v.value as FormValues[K], source: v.source, edited: false };
  const fromCatalog = catalogValue(entry, field);
  if (fromCatalog !== undefined) return { value: fromCatalog, source: 'catalog', edited: false };
  return { value: null, source: null, edited: false };
}

/**
 * The form as it opens: each field from the person, then the printer, then
 * the chosen catalog profile, which is the one picked before, else the one
 * the printer matches (`hints`), else none.
 */
export function prefillProfileForm(profile: PrinterProfile, catalog: readonly CatalogProfile[], hints: readonly (string | null | undefined)[]): ProfileForm {
  const picked = profile.catalog_profile ? catalog.find(c => c.id === profile.catalog_profile?.id) : undefined;
  const entry = picked ?? (profile.catalog_profile ? undefined : matchCatalog(catalog, hints));
  const catalogId = entry?.id ?? (profile.catalog_profile ? profile.catalog_profile.id : null);
  const fields = {} as ProfileForm['fields'];
  for (const f of FORM_FIELDS) (fields as Record<FormField, FormEntry>)[f] = fill(profile, entry, f);
  return { catalogId, fields };
}

/** The person chose another model (or `null`, `None of these`): the fields that came from the catalog are filled again. */
export function chooseCatalog(form: ProfileForm, catalog: readonly CatalogProfile[], catalogId: string | null): ProfileForm {
  const entry = catalogId ? catalog.find(c => c.id === catalogId) : undefined;
  const fields = { ...form.fields };
  for (const f of FORM_FIELDS) {
    const now = fields[f];
    if (now.edited || now.source === 'person' || now.source === 'detected') continue;
    const fromCatalog = catalogValue(entry, f);
    (fields as Record<FormField, FormEntry>)[f] = fromCatalog !== undefined ? { value: fromCatalog, source: 'catalog', edited: false } : { value: null, source: null, edited: false };
  }
  return { catalogId: entry ? entry.id : null, fields };
}

/** The person typed or picked a value (`null`: cleared). */
export function editField<K extends FormField>(form: ProfileForm, field: K, value: FormValues[K] | null): ProfileForm {
  return { ...form, fields: { ...form.fields, [field]: { value, source: value === null ? null : 'person', edited: true } } };
}

function same(a: unknown, b: unknown): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}

/**
 * The one settings change the form saves (app-ui.md, "The profile form"):
 * the chosen catalog profile with its values and identity; each field the
 * person changed and each field filled from the catalog as the person's
 * `machine.*` value; a cleared field of the person's unset. A value from the
 * printer is not copied. It carries `base_version`, the profile's
 * `version` (G-04). Empty (`{}`) when there is nothing to change.
 */
export function profileChange(form: ProfileForm, profile: PrinterProfile, catalog: readonly CatalogProfile[]): ChangeRequest {
  const set: Record<string, unknown> = {};
  const unset: string[] = [];
  const entry = form.catalogId ? catalog.find(c => c.id === form.catalogId) : undefined;
  if (entry) {
    if (profile.catalog_profile?.id !== entry.id) {
      set['machine.catalog_profile'] = { id: entry.id, name: entry.label, ...entry.values };
      set['identity.make'] = entry.make;
      set['identity.model'] = entry.model;
    }
  } else if (form.catalogId === null && profile.catalog_profile) {
    unset.push('machine.catalog_profile');
  }
  for (const f of FORM_FIELDS) {
    const now = form.fields[f];
    const was = profile.values[f];
    const key = `machine.${f}`;
    if (now.edited) {
      if (now.value === null) {
        if (was.source === 'person') unset.push(key);
      } else if (!(was.source === 'person' && same(was.value, now.value))) {
        set[key] = now.value;
      }
    } else if (now.source === 'catalog' && now.value !== null) {
      set[key] = now.value;
    }
  }
  const change: ChangeRequest = {};
  if (Object.keys(set).length > 0) change.set = set;
  if (unset.length > 0) change.unset = unset;
  // Saved against the version the form was filled from (G-04): if the
  // printer's layer moved on since, the server answers 409 version_conflict.
  if (!isEmptyChange(change)) change.base_version = profile.version;
  return change;
}

export function isEmptyChange(change: ChangeRequest): boolean {
  return !change.set && !change.unset;
}

/** What a profile form says when its save met a `409 version_conflict` (printers-api.md, "Saving against the version shown"). */
export const PROFILE_CHANGED_WORDS = "This printer's profile changed since. These are the values now: check them and save again.";

/** Whether a refused profile change was a `409 version_conflict`: the form reads the profile again and shows the values now. */
export function isVersionConflict(e: unknown): boolean {
  return typeof e === 'object' && e !== null && (e as { code?: unknown }).code === 'version_conflict';
}

// --- Words -----------------------------------------------------------------------

function mm(n: number): string {
  return `${n}`;
}

function volumeWords(v: BuildVolume): string {
  return `${mm(v.x)} × ${mm(v.y)} × ${mm(v.z)} mm`;
}

/** A nozzle material as said: a machine word (`hardened_steel`, as an agent may write it) in words. */
function materialWords(material: string | null): string | null {
  return material === null ? null : material.replace(/_/g, ' ');
}

function nozzleWords(size: number | null, material: string | null): string {
  return [size !== null ? `${size} mm` : undefined, materialWords(material) ?? undefined].filter(Boolean).join(' ');
}

interface PairPart {
  id: string;
  label: string;
  text: string | null;
  source: ProfileSource | null | undefined;
  agent?: AgentMark;
  key?: string;
}

/** What a part's mark says, to tell whether two parts share it. */
function markOf(p: PairPart): string {
  return p.agent ? agentMarkWords(p.agent) : String(p.source ?? '');
}

function factOf(p: PairPart & { text: string }): ProfileFact {
  const fact: ProfileFact = { id: p.id, label: p.label, value: p.text, source: p.source ?? undefined };
  if (p.agent) {
    fact.agent = p.agent;
    if (p.key) fact.keys = [p.key];
  }
  return fact;
}

/** Two values on one row share a mark when they share a source, else take a row each. */
function pair(facts: ProfileFact[], id: string, label: string, a: PairPart, b: PairPart, joined: string): void {
  if (a.text === null && b.text === null) return;
  if (a.text !== null && b.text !== null && markOf(a) !== markOf(b)) {
    facts.push(factOf(a as PairPart & { text: string }));
    facts.push(factOf(b as PairPart & { text: string }));
    return;
  }
  const lead = a.text !== null ? a : b;
  const fact: ProfileFact = { id, label, value: joined, source: lead.source ?? undefined };
  if (lead.agent) fact.agent = lead.agent;
  const keys = [a, b].filter(p => p.text !== null && p.agent && p.key).map(p => p.key as string);
  if (keys.length > 0) fact.keys = keys;
  facts.push(fact);
}

function connectionWords(printer: PrinterRecord): string {
  const c = printer.connection;
  return c.kind === 'usb' ? `USB · ${c.port}` : `Network · ${c.host}`;
}

/** The cap in force and its source: the printer's own reported maximum, else the person's (a catalog value never sets one). */
function capSource(cap: number | null, max: { value: number | null; source: ProfileSource | null }): ProfileSource | null {
  if (cap === null) return null;
  if (max.value === cap && max.source === 'detected') return 'detected';
  return 'person';
}

/**
 * `This printer` on the printer page (app-ui.md, "Printers and the printer
 * page", part 5): the effective profile's values with their sources, the
 * caps in force, and the connection. Only what is known; with no profile
 * (not read yet), the connection alone. With the printer settings
 * document's `marks`, a value of the person's layer that an agent set
 * carries the agent's mark (ADR-0037).
 */
export function readPrinterProfile(printer: PrinterRecord, profile: PrinterProfile | undefined, marks?: Record<string, SettingsMark>): ProfileFact[] {
  const facts: ProfileFact[] = [];
  if (profile) {
    const v = profile.values;
    // Only a value of the person's layer (`machine.*`) can carry an agent's mark.
    const agentOf = (field: Exclude<keyof PrinterProfile['values'], 'machine_type'>): AgentMark | undefined =>
      v[field].source === 'person' ? agentMark(marks, `machine.${field}`) : undefined;
    const single = (id: string, label: string, value: string, field: Exclude<keyof PrinterProfile['values'], 'machine_type'>): ProfileFact =>
      factOf({ id, label, text: value, source: v[field].source, agent: agentOf(field), key: v[field].source === 'person' ? `machine.${field}` : undefined });
    if (v.build_volume_mm.value) facts.push(single('bed', 'Bed size', volumeWords(v.build_volume_mm.value), 'build_volume_mm'));
    const size = v.nozzle_diameter_mm.value;
    const material = v.nozzle_material.value;
    pair(
      facts,
      'nozzle',
      'Nozzle',
      {
        id: 'nozzle-size',
        label: 'Nozzle',
        text: size !== null ? `${size} mm` : null,
        source: v.nozzle_diameter_mm.source,
        agent: agentOf('nozzle_diameter_mm'),
        key: v.nozzle_diameter_mm.source === 'person' ? 'machine.nozzle_diameter_mm' : undefined,
      },
      {
        id: 'nozzle-material',
        label: 'Material',
        text: materialWords(material),
        source: v.nozzle_material.source,
        agent: agentOf('nozzle_material'),
        key: v.nozzle_material.source === 'person' ? 'machine.nozzle_material' : undefined,
      },
      nozzleWords(size, material),
    );
    if (v.leveling.value) facts.push(single('leveling', 'Bed levelling', LEVELING_WORDS[v.leveling.value], 'leveling'));
    if (v.extruder.value) facts.push(single('extruder', 'Extruder', EXTRUDER_WORDS[v.extruder.value], 'extruder'));
    const caps = profile.temperature_caps;
    const nozzleSource = capSource(caps.nozzle_c, v.max_nozzle_c);
    const bedSource = capSource(caps.bed_c, v.max_bed_c);
    if (caps.nozzle_c === null && caps.bed_c === null) {
      facts.push({ id: 'hottest', label: 'Hottest allowed', value: 'Not set' });
    } else {
      const n = caps.nozzle_c !== null ? `Nozzle ${caps.nozzle_c}°` : 'Nozzle not set';
      const b = caps.bed_c !== null ? `Bed ${caps.bed_c}°` : 'Bed not set';
      pair(
        facts,
        'hottest',
        'Hottest allowed',
        { id: 'hottest-nozzle', label: 'Hottest nozzle', text: caps.nozzle_c !== null ? `${caps.nozzle_c}°` : null, source: nozzleSource },
        { id: 'hottest-bed', label: 'Hottest bed', text: caps.bed_c !== null ? `${caps.bed_c}°` : null, source: bedSource },
        `${n} · ${b}`,
      );
    }
    if (v.firmware.value) facts.push({ id: 'firmware', label: 'Firmware', value: v.firmware.value, source: v.firmware.source ?? undefined });
  }
  facts.push({ id: 'connection', label: 'Connection', value: connectionWords(printer) });
  return facts;
}

/**
 * The rows of Add printer's `Is this right?`: the form as prefilled, each
 * value with its source. Unknown values are left out.
 */
export function readProfileForm(form: ProfileForm): ProfileFact[] {
  const f = form.fields;
  const facts: ProfileFact[] = [];
  if (f.build_volume_mm.value) facts.push({ id: 'bed', label: 'Bed size', value: volumeWords(f.build_volume_mm.value), source: f.build_volume_mm.source ?? undefined });
  pair(
    facts,
    'nozzle',
    'Nozzle',
    { id: 'nozzle-size', label: 'Nozzle', text: f.nozzle_diameter_mm.value !== null ? `${f.nozzle_diameter_mm.value} mm` : null, source: f.nozzle_diameter_mm.source },
    { id: 'nozzle-material', label: 'Material', text: f.nozzle_material.value, source: f.nozzle_material.source },
    nozzleWords(f.nozzle_diameter_mm.value, f.nozzle_material.value),
  );
  if (f.leveling.value) facts.push({ id: 'leveling', label: 'Bed levelling', value: LEVELING_WORDS[f.leveling.value], source: f.leveling.source ?? undefined });
  if (f.extruder.value) facts.push({ id: 'extruder', label: 'Extruder', value: EXTRUDER_WORDS[f.extruder.value], source: f.extruder.source ?? undefined });
  const n = f.max_nozzle_c.value;
  const b = f.max_bed_c.value;
  if (n === null && b === null) {
    facts.push({ id: 'hottest', label: 'Hottest allowed', value: 'Not set' });
  } else {
    pair(
      facts,
      'hottest',
      'Hottest allowed',
      { id: 'hottest-nozzle', label: 'Hottest nozzle', text: n !== null ? `${n}°` : null, source: f.max_nozzle_c.source },
      { id: 'hottest-bed', label: 'Hottest bed', text: b !== null ? `${b}°` : null, source: f.max_bed_c.source },
      `${n !== null ? `Nozzle ${n}°` : 'Nozzle not set'} · ${b !== null ? `Bed ${b}°` : 'Bed not set'}`,
    );
  }
  return facts;
}

/** Whether any value of the profile came from the printer (it has reported). */
export function hasDetected(profile: PrinterProfile): boolean {
  return Object.values(profile.values).some(v => v.source === 'detected');
}

/**
 * Under the safety limits' two fields, on the phone and in the Windows app
 * (app-ui.md, "Safety limits"): they are not the profile's hottest nozzle
 * and bed a second time.
 */
export const SAFETY_LIMITS_NOTE =
  "Refab never heats above these, or above this printer's hottest nozzle and bed, whichever is lower.";
