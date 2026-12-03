// The fake PC with what the frame reads and taps (app-ui.md), answering as
// services/api does: the job list with its filters, the kill switch and its
// release, the person's controls, a printer scan, adding a printer, the
// printer profile (printers-api.md, "Printer profile"), settings changes,
// saved projects (projects.md, "HTTP API": the list, one project, a person's note),
// the printer logbook with Undo, confirming and proposals (printers-api.md,
// "Logbook" and "Set-up changes, Undo, confirming and proposals"), and
// Settings → Assistant (./assistant-pc.ts).

import type { LogAuthor, LogEntry, LogKind, LogPage, Proposal, SettingsMark } from '@refab/client/api/logbook';
import type { JobRecord } from '../src/api/pending.ts';
import type { Project, ProjectFile, ProjectNote, ProjectSummary } from '../src/api/projects.ts';
import { TransportError } from '../src/api/transport.ts';
import type { PinnedRequest, PinnedResponse } from '../src/api/transport.ts';
import type { FoundPrinter, PrinterProfile, PrinterSettingsDoc, ScanResponse, Sourced } from '../src/api/types.ts';
import type { SlicerStatus } from '@refab/client/api/types';
import { CREDENTIAL, FakePc, NOW_S } from '../testkit/fake-pc.ts';
import { AssistantServer, withAssistant } from './assistant-pc.ts';

function json(status: number, value: unknown): PinnedResponse {
  return { status, body: JSON.stringify(value) };
}

export function error(status: number, code: string, message: string): PinnedResponse {
  return json(status, { error: { code, message } });
}

const at = (agoS: number): string => new Date((NOW_S - agoS) * 1000).toISOString();

const FINAL = ['completed', 'failed', 'cancelled', 'not_delivered'];

const NONE: Sourced<never> = { value: null, source: null };

/** A profile where no source knows anything; `values` overrides some fields. */
export function profileOf(printerId: string, values: Partial<PrinterProfile['values']> = {}, extra: Partial<PrinterProfile> = {}): PrinterProfile {
  return {
    printer_id: printerId,
    version: 4,
    catalog_profile: null,
    values: {
      build_volume_mm: NONE,
      nozzle_diameter_mm: NONE,
      nozzle_material: NONE,
      extruder: NONE,
      leveling: NONE,
      mesh_saved: NONE,
      heated_bed: NONE,
      probe_offset_mm: NONE,
      max_nozzle_c: NONE,
      max_bed_c: NONE,
      max_speed_mm_s: NONE,
      max_accel_mm_s2: NONE,
      firmware: NONE,
      ...values,
    },
    temperature_caps: { nozzle_c: null, bed_c: null },
    ...extra,
  };
}

/**
 * A stock Ender 3 just added: Marlin reported its firmware, no probe and a
 * heated bed (`M115`, `M503`); it never reports its bed size or nozzle.
 */
export function reportedEnder3(printerId: string): PrinterProfile {
  return profileOf(printerId, {
    leveling: { value: 'none', source: 'detected' },
    heated_bed: { value: true, source: 'detected' },
    max_speed_mm_s: { value: 500, source: 'detected' },
    firmware: { value: 'Marlin 2.0.9.3', source: 'detected' },
  });
}

/** The Ender 3 on this install after its form was saved: the person's values, the printer's, and the catalog's heated bed. */
export function setUpEnder3(printerId: string): PrinterProfile {
  return profileOf(
    printerId,
    {
      build_volume_mm: { value: { x: 220, y: 220, z: 250 }, source: 'person' },
      nozzle_diameter_mm: { value: 0.4, source: 'person' },
      nozzle_material: { value: 'brass', source: 'person' },
      leveling: { value: 'manual', source: 'person' },
      heated_bed: { value: true, source: 'detected' },
      max_nozzle_c: { value: 260, source: 'person' },
      max_bed_c: { value: 110, source: 'person' },
      firmware: { value: 'Marlin 2.0.9.3', source: 'detected' },
    },
    { catalog_profile: { id: 'creality_ender_3', name: 'Creality Ender 3 (stock firmware)' }, temperature_caps: { nozzle_c: 260, bed_c: 100 } },
  );
}

/** The one change `Looks right` sends for a stock Ender 3 that reported only its firmware, levelling and heated bed. */
export const ENDER3_CHANGE = {
  set: {
    'machine.catalog_profile': {
      id: 'creality_ender_3',
      name: 'Creality Ender 3 (stock firmware)',
      build_volume_mm: { x: 220, y: 220, z: 250 },
      nozzle_diameter_mm: 0.4,
      max_nozzle_c: 260,
      max_bed_c: 110,
      heated_bed: true,
    },
    'identity.make': 'Creality',
    'identity.model': 'Ender 3',
    'machine.build_volume_mm': { x: 220, y: 220, z: 250 },
    'machine.nozzle_diameter_mm': 0.4,
    'machine.max_nozzle_c': 260,
    'machine.max_bed_c': 110,
  },
  // The version of the profile it was filled from (G-04): every fake profile is at 4.
  base_version: 4,
};

const ROUTES: readonly [string, RegExp][] = [
  ['GET', /^\/v1\/jobs$/],
  ['GET', /^\/v1\/jobs\/[^/]+$/],
  ['GET', /^\/v1\/kill-switch$/],
  ['POST', /^\/v1\/kill-switch(\/release)?$/],
  ['POST', /^\/v1\/jobs\/[^/]+\/(pause|resume|cancel)$/],
  ['POST', /^\/v1\/printers\/[^/]+\/(temperature|home)$/],
  ['POST', /^\/v1\/printers\/scan$/],
  ['POST', /^\/v1\/printers\/probe$/],
  ['GET', /^\/v1\/projects$/],
  ['GET', /^\/v1\/projects\/[^/]+$/],
  ['POST', /^\/v1\/projects\/[^/]+\/notes$/],
  ['POST', /^\/v1\/printers$/],
  ['GET', /^\/v1\/printers\/[^/]+\/profile$/],
  ['PATCH', /^\/v1\/settings\/printer\/[^/]+$/],
  ['GET', /^\/v1\/printers\/[^/]+\/log$/],
  ['POST', /^\/v1\/printers\/[^/]+\/log$/],
  ['PATCH', /^\/v1\/printers\/[^/]+\/log\/[^/]+$/],
  ['DELETE', /^\/v1\/printers\/[^/]+\/log\/[^/]+$/],
  ['POST', /^\/v1\/printers\/[^/]+\/log\/[^/]+\/answer$/],
  ['POST', /^\/v1\/settings\/printer\/[^/]+\/versions\/\d+\/undo$/],
  ['POST', /^\/v1\/settings\/printer\/[^/]+\/confirm$/],
  ['GET', /^\/v1\/settings\/proposals$/],
  ['GET', /^\/v1\/settings\/proposals\/[^/]+$/],
  ['POST', /^\/v1\/settings\/proposals\/[^/]+\/dismiss$/],
  ['PATCH', /^\/v1\/printers\/[^/]+$/],
  ['GET', /^\/v1\/slicer$/],
];

const PHONE_AUTHOR: LogAuthor = { kind: 'person', id: 'phone:pho_01TESTPHONE', name: 'Phone' };
export const ASSISTANT_AUTHOR: LogAuthor = { kind: 'agent', id: 'agt_01ASSISTANT', name: 'Assistant' };
const DETECTION: LogAuthor = { kind: 'detection', id: 'detection', name: 'Detected' };

/** One logbook entry as the server answers it; `over` sets the rest. */
export function logEntry(printerId: string, entryId: string, kind: LogKind, text: string, agoS: number, over: Partial<LogEntry> = {}): LogEntry {
  return {
    entry_id: entryId,
    printer_id: printerId as LogEntry['printer_id'],
    at: NOW_S - agoS,
    recorded_at: NOW_S - agoS,
    kind,
    text,
    source: 'person',
    author: PHONE_AUTHOR,
    detected: null,
    question: null,
    answer: null,
    changes: [],
    edited: null,
    ...over,
  };
}

const EMPTY_COUNTERS: LogPage['counters'] = { prints_since_levelling: null, nozzle_hours: null, prints_since_nozzle_change: null, days_since_cleaned: null };

/** An agent's mark on a key in a printer's layer, not yet confirmed. */
export function agentMark(version: number, agoS: number): SettingsMark {
  return { by_kind: 'agent', by_id: 'agt_01ASSISTANT', by_name: 'Assistant', version, at: NOW_S - agoS, confirmed: null };
}

/** A change the Assistant prepared for the Mk4: a bigger nozzle and a hotter cap. */
export function mk4Proposal(over: Partial<Proposal> = {}): Proposal {
  return {
    proposal_id: 'spr_01MK4NOZZLE',
    scope: 'printer',
    id: 'prn_mk4',
    base_version: 3,
    items: [
      { key: 'machine.nozzle_diameter_mm', now: 0.6, proposed: 0.8, class: 'setup' },
      { key: 'safety.max_nozzle_c', now: 260, proposed: 280, class: 'safety' },
    ],
    reason: 'You said you fitted a 0.8 hardened nozzle.',
    by: { kind: 'agent', id: 'agt_01ASSISTANT', name: 'Assistant' },
    state: 'waiting',
    created_at: NOW_S - 600,
    closed_at: null,
    ...over,
  };
}

/**
 * The logbook fixture: the Ender 3's nozzle the person told the Assistant
 * about (0.4 to 0.6, with Undo), a detected mesh change asking `Did you
 * relevel?`, the person's own entry and a relevel due after 52 prints; the
 * Mk4 under auto-approve with a nozzle the Assistant set and no person has
 * checked, and a suggested change waiting.
 */
export function withLogbook(pc: FramePc): FramePc {
  pc.profiles.prn_ender3.values.nozzle_diameter_mm = { value: 0.6, source: 'person' };
  pc.settingsDocs.prn_ender3 = { ...pc.settingsDocs.prn_ender3, version: 12, marks: { 'machine.nozzle_diameter_mm': agentMark(12, 3600) } };
  pc.logs.prn_ender3 = {
    entries: [
      logEntry('prn_ender3', 'pev_01ENDERNOZZLE', 'nozzle_changed', 'Fitted a 0.6 nozzle', 3600, {
        source: 'told',
        author: ASSISTANT_AUTHOR,
        changes: [{ version: 12, key: 'machine.nozzle_diameter_mm', before: 0.4, after: 0.6, undone: false }],
      }),
      logEntry('prn_ender3', 'pev_01ENDERMESH', 'calibrated', 'Bed mesh changed', 86400, {
        source: 'detected',
        author: DETECTION,
        detected: { event: 'mesh_changed', detail: null, count: 1 },
        question: { text: 'Did you relevel?', yes_kind: 'levelled' },
      }),
      logEntry('prn_ender3', 'pev_01ENDERCLEAN', 'cleaned', 'Wiped the bed', 3 * 86400),
    ],
    counters: { ...EMPTY_COUNTERS, prints_since_levelling: 52 },
    due: ['relevel'],
    next_before: null,
  };
  pc.profiles.prn_mk4 = profileOf('prn_mk4', { nozzle_diameter_mm: { value: 0.6, source: 'person' } });
  pc.settingsDocs.prn_mk4 = { ...pc.settingsDocs.prn_mk4, version: 3, marks: { 'machine.nozzle_diameter_mm': agentMark(3, 7200) } };
  pc.proposalList = [mk4Proposal()];
  return pc;
}

/** A Refab ID of this prefix, as the server makes them (`prj_01J…`). */
export const pid = (prefix: string, tail: string): string => `${prefix}_01JEZ3Q6V8C${tail.padStart(15, '0')}`;

export const KNOB = pid('prj', 'P1');
export const SHELF = pid('prj', 'P2');
export const OLD = pid('prj', 'P3');
const DESIGN = pid('dsn', 'D1');
const JOB = pid('job', 'J1');
const PHONE = { kind: 'person' as const, id: 'phone:pho_01TESTPHONE' };
const SYSTEM = { kind: 'system' as const, id: null };

function file(n: string, role: ProjectFile['role'], path: string, bytes: number, from: Partial<ProjectFile['from']> & { kind: ProjectFile['from']['kind'] }): ProjectFile {
  return {
    file_id: pid('fil', n),
    role,
    path,
    sha256: '0'.repeat(64),
    bytes,
    media_type: 'application/octet-stream',
    created_by: from.kind === 'upload' || from.kind === 'capture' ? PHONE : SYSTEM,
    created_at: at(7200),
    from: { design_id: null, version: null, job_id: null, ...from },
  };
}

/** A knob, photographed, scanned, modelled and printed once (projects.md, "Example"). */
function knob(): Project {
  const photos = Array.from({ length: 8 }, (_, i) =>
    file(`F${i + 1}`, 'photo', `photos/${DESIGN}/${String(i + 1).padStart(4, '0')}.jpg`, 2_481_152, { kind: 'capture', design_id: DESIGN }),
  );
  return {
    schema_version: 1,
    project_id: KNOB,
    name: 'Amplifier knob',
    status: 'active',
    created_at: at(9000),
    updated_at: at(1800),
    imported_from: null,
    designs: [
      {
        design_id: DESIGN,
        name: 'Control knob',
        source: 'photos',
        state: 'approved',
        versions: [
          {
            version: 1,
            version_id: pid('dsv', 'V1'),
            state: 'approved',
            change_summary: 'First version from the scan and the shaft measurement.',
            document: `cad/${DESIGN}/v1/design.json`,
            created_by: { kind: 'agent', id: 'agt_01JEZ3Q6V8C0000000000000A1' },
            created_at: at(5400),
            approved: { by: 'phone:pho_01TESTPHONE', at: at(3600) },
          },
        ],
      },
    ],
    files: [
      ...photos,
      file('S1', 'scan', `scans/${DESIGN}/cad_mesh.stl`, 912_000, { kind: 'scan', design_id: DESIGN }),
      file('C1', 'cad', `cad/${DESIGN}/v1/design.json`, 4_100, { kind: 'design_version', design_id: DESIGN, version: 1 }),
      file('C2', 'cad', `cad/${DESIGN}/v1/part.step`, 61_000, { kind: 'design_version', design_id: DESIGN, version: 1 }),
      file('M1', 'model', `models/${DESIGN}/v1/part.stl`, 120_400, { kind: 'design_version', design_id: DESIGN, version: 1 }),
      file('M2', 'model', `models/${DESIGN}/v1/part.3mf`, 81_233, { kind: 'design_version', design_id: DESIGN, version: 1 }),
      file('R1', 'render', `renders/${DESIGN}/v1/iso.png`, 40_000, { kind: 'design_version', design_id: DESIGN, version: 1 }),
      file('G1', 'gcode', `gcode/${JOB}.gcode`, 1_700_000, { kind: 'slice', design_id: DESIGN, version: 1, job_id: JOB }),
      file('U1', 'file', 'files/shaft-drawing.pdf', 51_000, { kind: 'upload' }),
    ],
    jobs: [
      {
        job_id: JOB,
        name: 'Control knob v1',
        printer_id: 'prn_ender3',
        printer_name: 'Ender 3',
        state: 'completed',
        design_id: DESIGN,
        version: 1,
        piece: null,
        gcode_file_id: pid('fil', 'G1'),
        created_at: at(3000),
        updated_at: at(1800),
      },
    ],
    notes: [
      {
        note_id: pid('nte', 'N1'),
        author: { kind: 'agent', id: 'agt_01JEZ3Q6V8C0000000000000A1', name: 'Refab Assistant' },
        text: 'The shaft is a 6 mm D-shaft.',
        imported: false,
        created_at: at(6000),
        updated_at: at(6000),
      },
      {
        note_id: pid('nte', 'N2'),
        author: { kind: 'person', id: 'phone:pho_01TESTPHONE', name: 'Pixel 8' },
        text: 'Printed in PETG: the fit was tight by about 0.2 mm.',
        imported: false,
        created_at: at(1800),
        updated_at: at(1800),
      },
    ],
    bytes_total: 0,
  };
}

function empty(id: string, name: string, status: Project['status'], agoS: number): Project {
  return { schema_version: 1, project_id: id, name, status, created_at: at(agoS), updated_at: at(agoS), imported_from: null, designs: [], files: [], jobs: [], notes: [], bytes_total: 0 };
}

function summaryOf(p: Project): ProjectSummary {
  return {
    project_id: p.project_id,
    name: p.name,
    status: p.status,
    designs: p.designs.length,
    files: p.files.length,
    jobs: p.jobs.length,
    notes: p.notes.length,
    bytes_total: p.files.reduce((n, f) => n + f.bytes, 0),
    thumbnail_file_id: null,
    updated_at: p.updated_at,
  };
}


/** A network printer a scan or a probe found (M2). */
export function network(address: string, extra: Partial<FoundPrinter> = {}): FoundPrinter {
  return {
    device_id: 'dev_01PC',
    discovery_key: `net:moonraker:${address}`,
    transport: 'network',
    driver: 'moonraker',
    name: 'voron',
    model: null,
    address,
    source: 'mdns',
    needs_key: false,
    checked: true,
    added_printer_id: null,
    ...extra,
  };
}

export function usb(port: string, extra: Partial<FoundPrinter> = {}): FoundPrinter {
  return {
    device_id: 'dev_01PC',
    discovery_key: `usb:${port}`,
    transport: 'usb',
    driver: 'marlin_usb',
    name: null,
    model: null,
    address: port,
    added_printer_id: null,
    ...extra,
  };
}

function newDoc(printerId: string): PrinterSettingsDoc {
  return {
    scope: 'printer',
    id: printerId,
    version: 0,
    layer: {},
    resolved: {
      approval_mode: 'always_ask',
      safety: { max_nozzle_c: null, max_bed_c: null, require_bed_clear: true },
      auto_approve: { bed_clear_ack: null },
    },
    violations: [],
    local: { allow_auto_approve: false },
  };
}

export class FramePc extends FakePc {
  /** Every job, newest first, as `GET /v1/jobs` lists them. */
  jobList: JobRecord[] = [
    {
      job_id: 'job_clip',
      name: 'Cable clip',
      printer_id: 'prn_mk4',
      printer_name: 'Workshop Mk4',
      state: 'awaiting_approval',
      approval_request_id: 'apr_mk4',
      created_at: at(60),
      updated_at: at(60),
    },
    { job_id: 'job_bracket', name: 'Shelf bracket', printer_id: 'prn_ender3', printer_name: 'Ender 3', state: 'queued', queue_position: 2, created_at: at(120), updated_at: at(120) },
    { job_id: 'job_hook', name: 'Wall hook', printer_id: 'prn_ender3', printer_name: 'Ender 3', state: 'queued', queue_position: 1, created_at: at(300), updated_at: at(300) },
    { job_id: 'job_cube', name: '20 mm cube', printer_id: 'prn_ender3', printer_name: 'Ender 3', state: 'printing', created_at: at(3600), updated_at: at(1800) },
    { job_id: 'job_old', name: 'Old benchy', printer_id: 'prn_ender3', printer_name: 'Ender 3', state: 'completed', created_at: at(86400 * 2), updated_at: at(86400 * 2) },
  ];
  killSwitch = false;
  /** Saved projects, in no particular order: the server sorts. */
  projects: Project[] = [empty(SHELF, 'Shelf bracket', 'active', 86400 * 3), knob(), empty(OLD, 'Old clamp', 'archived', 86400 * 9)];
  /** Projects whose folder no longer passes its checks, with the problem (projects.md, "Needs attention"; G-06). */
  attention: Record<string, string> = {};
  /** Set to make a read fail with a server error. */
  failing = new Set<'jobs' | 'kill-switch' | 'profile'>();
  /** What `POST /v1/printers/scan` answers. */
  scan: PinnedResponse = json(200, {
    found: [usb('COM3', { name: 'USB-SERIAL CH340', model: 'Ender-3' })],
  } satisfies ScanResponse);
  /** What `POST /v1/printers/probe` answers (M2). */
  probe: PinnedResponse = json(422, { error: { code: 'probe_failed', message: 'the bridge found no printer it can use at that address', detail: { reason: 'not_a_printer' } } });
  /** Set to refuse an add or a settings change. */
  addError?: PinnedResponse;
  patchError?: PinnedResponse;
  /** Each printer's profile, as `GET /v1/printers/{printer_id}/profile` answers it. */
  profiles: Record<string, PrinterProfile> = { prn_ender3: setUpEnder3('prn_ender3') };
  /** The profile a printer added here answers, by how many times it was read (the printer reports after it connects). */
  newProfile: (printerId: string, reads: number) => PrinterProfile = id => reportedEnder3(id);
  /** Each printer's logbook, newest first (none: an empty logbook). */
  logs: Record<string, LogPage> = {};
  /** The proposals, in any state. */
  proposalList: Proposal[] = [];
  /** Set to refuse an Undo (e.g. `changed_since`). */
  undoError?: PinnedResponse;
  /** Set to refuse a Rename (G-01). */
  renameError?: PinnedResponse;
  /** What `GET /v1/slicer` answers (G-01). */
  slicer: SlicerStatus = {
    found: { kind: 'orcaslicer', name: 'OrcaSlicer', version: '2.1.1', path: 'C:\\Program Files\\OrcaSlicer\\orca-slicer.exe' },
    how: 'install_folder',
    chosen: null,
    override: false,
  };
  private reads = new Map<string, number>();
  private nextEntry = 1;
  /** Settings → Assistant's routes (./assistant-pc.ts). */
  readonly assistant = new AssistantServer();

  constructor() {
    super();
    withAssistant(this, this.assistant);
  }

  override async request(r: PinnedRequest): Promise<PinnedResponse> {
    const url = new URL(r.url);
    if (!ROUTES.some(([method, re]) => method === r.method && re.test(url.pathname))) return super.request(r);
    const settingsPatch = r.method === 'PATCH' && /^\/v1\/settings\/printer\/[^/]+$/.test(url.pathname);
    if (settingsPatch && !this.patchError) {
      // A save of a proposal closes it (`saved`), as the server's `save_proposal` does.
      const { proposal_id } = JSON.parse(r.body ?? '{}') as { proposal_id?: string };
      const found = proposal_id ? this.proposalList.find(p => p.proposal_id === proposal_id) : undefined;
      if (found) Object.assign(found, { state: 'saved', closed_at: NOW_S });
      return super.request(r);
    }
    if (this.unreachable) throw new TransportError('unreachable', 'no route to host');
    if (r.fingerprint !== this.certificate) throw new TransportError('certificate_mismatch', 'pin');
    this.requests.push({ method: r.method, path: url.pathname + url.search, headers: { ...r.headers }, body: r.body, fingerprint: r.fingerprint });
    if (!this.paired || r.headers.Authorization !== `Bearer ${CREDENTIAL}`) return json(401, { error: { code: 'unauthenticated', message: 'no' } });
    const path = url.pathname;
    if (settingsPatch) return this.patchError as PinnedResponse;
    const logbook = this.logbook(r.method, path, url, r.body);
    if (logbook) return logbook;
    if (r.method === 'GET' && path === '/v1/jobs') {
      if (this.failing.has('jobs')) return json(500, { error: { code: 'internal', message: 'jobs unavailable' } });
      const printerId = url.searchParams.get('printer_id');
      const activeOnly = url.searchParams.get('active_only') === 'true';
      const limit = Number(url.searchParams.get('limit') ?? 50);
      const jobs = this.jobList.filter(j => (!printerId || j.printer_id === printerId) && (!activeOnly || !FINAL.includes(j.state))).slice(0, limit);
      return json(200, { jobs });
    }
    const one = r.method === 'GET' ? /^\/v1\/jobs\/([^/]+)$/.exec(path) : null;
    if (one) {
      const found = this.jobList.find(j => j.job_id === one[1]);
      return found ? json(200, { job: found }) : json(404, { error: { code: 'not_found', message: 'job' } });
    }
    const profile = r.method === 'GET' ? /^\/v1\/printers\/([^/]+)\/profile$/.exec(path) : null;
    if (profile) {
      if (this.failing.has('profile')) return json(500, { error: { code: 'internal', message: 'profile unavailable' } });
      const id = profile[1];
      if (!this.printers.some(p => p.printer_id === id)) return json(404, { error: { code: 'not_found', message: 'printer' } });
      const reads = this.reads.get(id);
      if (reads !== undefined) {
        this.reads.set(id, reads + 1);
        return json(200, { profile: this.newProfile(id, reads) });
      }
      return json(200, { profile: this.profiles[id] ?? profileOf(id) });
    }
    if (r.method === 'GET' && path === '/v1/kill-switch') {
      if (this.failing.has('kill-switch')) return json(500, { error: { code: 'internal', message: 'unavailable' } });
      return json(200, { kill_switch: { engaged: this.killSwitch } });
    }
    if (path === '/v1/kill-switch') {
      this.killSwitch = true;
      return json(200, { kill_switch: { engaged: true }, cancelled: [], held: [], printers: [], grants: [] });
    }
    if (path === '/v1/kill-switch/release') {
      this.killSwitch = false;
      return json(200, { kill_switch: { engaged: false }, released: [], grants: [] });
    }
    if (r.method === 'GET' && path === '/v1/projects') {
      const status = url.searchParams.get('status') ?? 'active';
      const limit = Number(url.searchParams.get('limit') ?? 50);
      const list = this.projects
        .filter(p => status === 'all' || p.status === status)
        .sort((a, b) => Date.parse(b.updated_at) - Date.parse(a.updated_at))
        .slice(0, limit);
      return json(200, { projects: list.map(p => ({ ...summaryOf(p), needs_attention: this.attention[p.project_id] ? { problem: this.attention[p.project_id] } : null })) });
    }
    const project = /^\/v1\/projects\/([^/]+)(\/notes)?$/.exec(path);
    if (project) {
      const found = this.projects.find(p => p.project_id === project[1]);
      if (!found) return json(404, { error: { code: 'not_found', message: 'project' } });
      const problem = this.attention[found.project_id];
      if (problem !== undefined) {
        return json(409, {
          error: {
            code: 'project_needs_attention',
            message: "the project's folder changed outside Refab and does not pass its checks",
            detail: { project_id: found.project_id, name: found.name, needs_attention: { problem } },
          },
        });
      }
      if (r.method === 'GET') return json(200, { project: { ...found, bytes_total: summaryOf(found).bytes_total } });
      if (found.status === 'archived') return json(409, { error: { code: 'project_archived', message: 'archived' } });
      const { text } = JSON.parse(r.body ?? '{}') as { text: string };
      const note: ProjectNote = {
        note_id: pid('nte', `N${found.notes.length + 10}`),
        author: { kind: 'person', id: 'phone:pho_01TESTPHONE', name: 'Test phone' },
        text,
        imported: false,
        created_at: at(0),
        updated_at: at(0),
      };
      found.notes.push(note);
      found.updated_at = at(0);
      return json(201, { note });
    }
    // Rename (G-01): the server trims the name and answers the printer.
    const rename = r.method === 'PATCH' ? /^\/v1\/printers\/([^/]+)$/.exec(path) : null;
    if (rename) {
      if (this.renameError) return this.renameError;
      const found = this.printers.find(p => p.printer_id === rename[1]);
      if (!found) return error(404, 'not_found', 'printer');
      found.name = (JSON.parse(r.body ?? '{}') as { name: string }).name.trim();
      return json(200, { printer: found });
    }
    if (r.method === 'GET' && path === '/v1/slicer') return json(200, { slicer: this.slicer });
    if (path === '/v1/printers/scan') return this.scan;
    if (path === '/v1/printers/probe') return this.probe;
    if (path === '/v1/printers') {
      if (this.addError) return this.addError;
      const body = JSON.parse(r.body ?? '{}') as { name: string; device_id: string; driver: string; connection: never; discovery_key?: string; access_code?: string };
      const printer = {
        printer_id: 'prn_new',
        device_id: body.device_id,
        name: body.name,
        driver: body.driver,
        connection: body.connection,
        discovery_key: body.discovery_key ?? null,
        state: null,
        local_settings: null,
        telemetry: null,
      };
      this.printers.push(printer);
      this.settingsDocs.prn_new = newDoc('prn_new');
      this.reads.set('prn_new', 0);
      return json(201, { printer, access_code_relayed: !!body.access_code });
    }
    const job = /^\/v1\/jobs\/([^/]+)\/(cancel|pause|resume)$/.exec(path);
    if (job) {
      const found = this.jobList.find(j => j.job_id === job[1]);
      if (!found) return json(404, { error: { code: 'not_found', message: 'job' } });
      return json(job[2] === 'cancel' ? 200 : 202, { job: found });
    }
    return json(202, { sent: {} });
  }

  /** The logbook, Undo, confirming and proposals routes (printers-api.md, "Logbook"). */
  private logbook(method: string, path: string, url: URL, body: string | undefined): PinnedResponse | undefined {
    const req = JSON.parse(body ?? '{}') as Record<string, unknown>;
    const page = (id: string): LogPage => (this.logs[id] ??= { entries: [], counters: { ...EMPTY_COUNTERS }, due: [], next_before: null });
    let m = /^\/v1\/printers\/([^/]+)\/log$/.exec(path);
    if (m) {
      const printerId = m[1];
      if (!this.printers.some(p => p.printer_id === printerId)) return error(404, 'not_found', 'printer');
      const log = page(printerId);
      if (method === 'GET') {
        const kinds = url.searchParams.getAll('kind');
        const sources = url.searchParams.getAll('source');
        const limit = Number(url.searchParams.get('limit') ?? 50);
        const entries = log.entries.filter(e => (kinds.length === 0 || kinds.includes(e.kind)) && (sources.length === 0 || sources.includes(e.source)));
        return json(200, { ...log, entries: entries.slice(0, limit), next_before: entries.length > limit ? entries[limit - 1].entry_id : null });
      }
      const entry = logEntry(printerId, `pev_01NEW${String(this.nextEntry++).padStart(4, '0')}`, req.kind as LogKind, (req.text as string | undefined) ?? '', 0, {
        ...(typeof req.at === 'number' ? { at: req.at } : {}),
      });
      log.entries.unshift(entry);
      log.entries.sort((a, b) => b.at - a.at);
      return json(201, { entry });
    }
    m = /^\/v1\/printers\/([^/]+)\/log\/([^/]+)(\/answer)?$/.exec(path);
    if (m) {
      const [printerId, entryId, answering] = [m[1], m[2], m[3]];
      const log = page(printerId);
      const entry = log.entries.find(e => e.entry_id === entryId);
      if (!entry) return error(404, 'not_found', 'entry');
      if (answering) {
        if (!entry.question || entry.answer) return error(409, 'no_open_question', 'This entry has no open question.');
        const answer = req.answer as 'yes' | 'no';
        entry.answer = { answer, by: PHONE_AUTHOR, at: NOW_S };
        if (answer === 'yes' && entry.question.yes_kind) entry.kind = entry.question.yes_kind;
        if (answer === 'yes' && entry.kind === 'levelled') {
          log.due = log.due.filter(d => d !== 'relevel');
          log.counters.prints_since_levelling = 0;
        }
        return json(200, { entry });
      }
      if (method === 'DELETE') {
        log.entries = log.entries.filter(e => e !== entry);
        return { status: 204, body: '' };
      }
      Object.assign(entry, req, { edited: { by: PHONE_AUTHOR, at: NOW_S } });
      return json(200, { entry });
    }
    m = /^\/v1\/settings\/printer\/([^/]+)\/versions\/(\d+)\/undo$/.exec(path);
    if (m) {
      if (this.undoError) return this.undoError;
      const [printerId, version] = [m[1], Number(m[2])];
      const doc = this.settingsDocs[printerId];
      if (!doc) return error(404, 'not_found', 'printer');
      const changes = (this.logs[printerId]?.entries ?? []).flatMap(e => e.changes.filter(c => c.version === version));
      if (changes.length === 0) return error(404, 'not_found', 'version');
      if (changes.every(c => c.undone)) return error(409, 'already_undone', 'That change was already undone.');
      const next = doc.version + 1;
      const marks = { ...(doc.marks ?? {}) };
      for (const c of changes) {
        c.undone = true;
        marks[c.key] = { by_kind: 'person', by_id: PHONE_AUTHOR.id, by_name: 'Phone', version: next, at: NOW_S, confirmed: null };
        const field = c.key.replace(/^machine\./, '');
        const profile = this.profiles[printerId];
        if (profile && field in profile.values) (profile.values as unknown as Record<string, Sourced<unknown>>)[field] = { value: c.before, source: 'person' };
      }
      // As the server's Undo: the change shows Undone; no new entry.
      this.settingsDocs[printerId] = { ...doc, version: next, marks };
      return json(200, { settings: this.settingsDocs[printerId] });
    }
    m = /^\/v1\/settings\/printer\/([^/]+)\/confirm$/.exec(path);
    if (m) {
      const printerId = m[1];
      const doc = this.settingsDocs[printerId];
      if (!doc) return error(404, 'not_found', 'printer');
      if (req.version !== doc.version) return error(409, 'version_conflict', 'The settings changed.');
      const marks = { ...(doc.marks ?? {}) };
      for (const k of req.keys as string[]) {
        const mark = marks[k];
        if (mark) marks[k] = { ...mark, confirmed: { by: PHONE_AUTHOR, at: NOW_S } };
      }
      this.settingsDocs[printerId] = { ...doc, marks };
      return json(200, { marks });
    }
    if (method === 'GET' && path === '/v1/settings/proposals') {
      const printerId = url.searchParams.get('printer_id');
      const state = url.searchParams.get('state') ?? 'waiting';
      return json(200, { proposals: this.proposalList.filter(p => (!printerId || (p.scope === 'printer' && p.id === printerId)) && p.state === state) });
    }
    m = /^\/v1\/settings\/proposals\/([^/]+)(\/dismiss)?$/.exec(path);
    if (m) {
      const proposalId = m[1];
      const found = this.proposalList.find(p => p.proposal_id === proposalId);
      if (!found) return error(404, 'not_found', 'proposal');
      if (m[2]) {
        if (found.state !== 'waiting') return error(409, 'proposal_closed', 'That suggestion is closed.');
        Object.assign(found, { state: 'dismissed', closed_at: NOW_S });
      }
      return json(200, { proposal: found });
    }
    return undefined;
  }
}
