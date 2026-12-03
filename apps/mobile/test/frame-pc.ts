// The fake PC with what the frame reads and taps (app-ui.md), answering as
// services/api does: the job list with its filters, the kill switch and its
// release, the person's controls, and a printer scan.

import type { JobRecord } from '../src/api/pending.ts';
import { TransportError } from '../src/api/transport.ts';
import type { PinnedRequest, PinnedResponse } from '../src/api/transport.ts';
import { CREDENTIAL, FakePc, NOW_S } from '../testkit/fake-pc.ts';

function json(status: number, value: unknown): PinnedResponse {
  return { status, body: JSON.stringify(value) };
}

const at = (agoS: number): string => new Date((NOW_S - agoS) * 1000).toISOString();

const FINAL = ['completed', 'failed', 'cancelled', 'not_delivered'];

const ROUTES: readonly [string, RegExp][] = [
  ['GET', /^\/v1\/jobs$/],
  ['GET', /^\/v1\/jobs\/[^/]+$/],
  ['GET', /^\/v1\/kill-switch$/],
  ['POST', /^\/v1\/kill-switch(\/release)?$/],
  ['POST', /^\/v1\/jobs\/[^/]+\/(pause|resume|cancel)$/],
  ['POST', /^\/v1\/printers\/[^/]+\/(temperature|home)$/],
  ['POST', /^\/v1\/printers\/scan$/],
];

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
  failing = new Set<'jobs' | 'kill-switch'>();

  override async request(r: PinnedRequest): Promise<PinnedResponse> {
    const url = new URL(r.url);
    if (!ROUTES.some(([method, re]) => method === r.method && re.test(url.pathname))) return super.request(r);
    if (this.unreachable) throw new TransportError('unreachable', 'no route to host');
    if (r.fingerprint !== this.certificate) throw new TransportError('certificate_mismatch', 'pin');
    this.requests.push({ method: r.method, path: url.pathname + url.search, headers: { ...r.headers }, body: r.body, fingerprint: r.fingerprint });
    if (!this.paired || r.headers.Authorization !== `Bearer ${CREDENTIAL}`) return json(401, { error: { code: 'unauthenticated', message: 'no' } });
    const path = url.pathname;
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
    if (path === '/v1/printers/scan') {
      return json(200, {
        found: [
          { device_id: 'dev_01PC', discovery_key: 'usb:COM3', transport: 'usb', driver: 'marlin_usb', name: 'USB-SERIAL CH340', model: null, address: 'COM3', added_printer_id: null },
        ],
      });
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
