// The fake PC with what the frame reads and taps (app-ui.md), answering as
// services/api does: the job list with its filters, the kill switch and its
// release, the person's controls, a printer scan, adding a printer, the
// printer profile (printers-api.md, "Printer profile"), settings changes,
// and saved projects (projects.md, "HTTP API": the list, one project, a person's note).

import type { JobRecord } from '../src/api/pending.ts';
import type { Project, ProjectFile, ProjectNote, ProjectSummary } from '../src/api/projects.ts';
import { TransportError } from '../src/api/transport.ts';
import type { PinnedRequest, PinnedResponse } from '../src/api/transport.ts';
import type { FoundPrinter, PrinterProfile, PrinterSettingsDoc, ScanResponse, Sourced } from '../src/api/types.ts';
import { CREDENTIAL, FakePc, NOW_S } from '../testkit/fake-pc.ts';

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
};

const ROUTES: readonly [string, RegExp][] = [
  ['GET', /^\/v1\/jobs$/],
  ['GET', /^\/v1\/jobs\/[^/]+$/],
  ['GET', /^\/v1\/kill-switch$/],
  ['POST', /^\/v1\/kill-switch(\/release)?$/],
  ['POST', /^\/v1\/jobs\/[^/]+\/(pause|resume|cancel)$/],
  ['POST', /^\/v1\/printers\/[^/]+\/(temperature|home)$/],
  ['POST', /^\/v1\/printers\/scan$/],
  ['GET', /^\/v1\/projects$/],
  ['GET', /^\/v1\/projects\/[^/]+$/],
  ['POST', /^\/v1\/projects\/[^/]+\/notes$/],
  ['POST', /^\/v1\/printers$/],
  ['GET', /^\/v1\/printers\/[^/]+\/profile$/],
  ['PATCH', /^\/v1\/settings\/printer\/[^/]+$/],
];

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
  /** Set to make a read fail with a server error. */
  failing = new Set<'jobs' | 'kill-switch' | 'profile'>();
  /** What `POST /v1/printers/scan` answers. */
  scan: PinnedResponse = json(200, {
    found: [usb('COM3', { name: 'USB-SERIAL CH340', model: 'Ender-3' })],
  } satisfies ScanResponse);
  /** Set to refuse an add or a settings change. */
  addError?: PinnedResponse;
  patchError?: PinnedResponse;
  /** Each printer's profile, as `GET /v1/printers/{printer_id}/profile` answers it. */
  profiles: Record<string, PrinterProfile> = { prn_ender3: setUpEnder3('prn_ender3') };
  /** The profile a printer added here answers, by how many times it was read (the printer reports after it connects). */
  newProfile: (printerId: string, reads: number) => PrinterProfile = id => reportedEnder3(id);
  private reads = new Map<string, number>();

  override async request(r: PinnedRequest): Promise<PinnedResponse> {
    const url = new URL(r.url);
    if (!ROUTES.some(([method, re]) => method === r.method && re.test(url.pathname))) return super.request(r);
    if (r.method === 'PATCH' && !this.patchError) return super.request(r);
    if (this.unreachable) throw new TransportError('unreachable', 'no route to host');
    if (r.fingerprint !== this.certificate) throw new TransportError('certificate_mismatch', 'pin');
    this.requests.push({ method: r.method, path: url.pathname + url.search, headers: { ...r.headers }, body: r.body, fingerprint: r.fingerprint });
    if (!this.paired || r.headers.Authorization !== `Bearer ${CREDENTIAL}`) return json(401, { error: { code: 'unauthenticated', message: 'no' } });
    const path = url.pathname;
    if (r.method === 'PATCH') return this.patchError as PinnedResponse;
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
      return json(200, { projects: list.map(summaryOf) });
    }
    const project = /^\/v1\/projects\/([^/]+)(\/notes)?$/.exec(path);
    if (project) {
      const found = this.projects.find(p => p.project_id === project[1]);
      if (!found) return json(404, { error: { code: 'not_found', message: 'project' } });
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
    if (path === '/v1/printers/scan') return this.scan;
    if (path === '/v1/printers') {
      if (this.addError) return this.addError;
      const body = JSON.parse(r.body ?? '{}') as { name: string; device_id: string; driver: string; connection: never; discovery_key?: string };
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
      return json(201, { printer, access_code_relayed: false });
    }
    const job = /^\/v1\/jobs\/([^/]+)\/(cancel|pause|resume)$/.exec(path);
    if (job) {
      const found = this.jobList.find(j => j.job_id === job[1]);
      if (!found) return json(404, { error: { code: 'not_found', message: 'job' } });
      return json(job[2] === 'cancel' ? 200 : 202, { job: found });
    }
    return json(202, { sent: {} });
  }
}
