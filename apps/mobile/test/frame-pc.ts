// The fake PC with what the frame reads and taps (app-ui.md), answering as
// services/api does: the job list with its filters, the kill switch and its
// release, the person's controls, a printer scan, adding a printer, the
// printer profile (printers-api.md, "Printer profile") and settings changes.

import type { JobRecord } from '../src/api/pending.ts';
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
  ['POST', /^\/v1\/printers$/],
  ['GET', /^\/v1\/printers\/[^/]+\/profile$/],
  ['PATCH', /^\/v1\/settings\/printer\/[^/]+$/],
];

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
  /** Set to make a read fail with a server error. */
  failing = new Set<'jobs' | 'kill-switch' | 'profile'>();
  /** What `POST /v1/printers/scan` answers. */
  scan: PinnedResponse = json(200, {
    found: [usb('COM3', { name: 'USB-SERIAL CH340' })],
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
