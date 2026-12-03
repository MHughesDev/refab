// The person's manual controls (jobs-api.md "Pause" and "Printer controls";
// M1-18), on each printer's page (app-ui.md): Pause and Resume only while a
// job prints or is paused, heat and home only while the printer is idle or
// paused, and a refusal shown in the server's own words. The app holds no
// cap: the server decides.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { PrinterState } from '@refab/protocol';
import type { JobRecord } from '../src/api/pending.ts';
import type { PinnedRequest, PinnedResponse } from '../src/api/transport.ts';
import type { PrinterRecord } from '../src/api/types.ts';
import { controlsFor, controlTargets } from '../src/ui/Controls.ts';
import { mountApp } from '../testkit/app.ts';
import { CREDENTIAL, FakePc } from '../testkit/fake-pc.ts';
import { fire, press, textOf } from '../testkit/render.ts';
import { openPrinter } from './nav.ts';

function json(status: number, value: unknown): PinnedResponse {
  return { status, body: JSON.stringify(value) };
}

const CONTROL_ROUTE = /^\/v1\/(jobs\/([^/]+)\/(pause|resume)|printers\/([^/]+)\/(temperature|home))$/;

/** The fake PC with the job list and the control routes, answering as services/api does. */
class ControlsPc extends FakePc {
  activeJobs: JobRecord[] = [
    { job_id: 'job_cube', name: '20 mm cube', printer_id: 'prn_ender3', printer_name: 'Ender 3', state: 'printing' },
  ];
  /** The server's caps; the app never sees them. */
  caps = { nozzle: 260, bed: 100 };

  override async request(r: PinnedRequest): Promise<PinnedResponse> {
    const url = new URL(r.url);
    const listJobs = r.method === 'GET' && url.pathname === '/v1/jobs';
    const m = r.method === 'POST' ? CONTROL_ROUTE.exec(url.pathname) : null;
    if (!listJobs && !m) return super.request(r);
    this.requests.push({ method: r.method, path: url.pathname + url.search, headers: { ...r.headers }, body: r.body, fingerprint: r.fingerprint });
    if (r.headers.Authorization !== `Bearer ${CREDENTIAL}`) return json(401, { error: { code: 'unauthenticated', message: 'no' } });
    if (listJobs) return json(200, { jobs: this.activeJobs });
    const [, , jobId, jobAction, printerId, printerAction] = m!;
    if (jobId) {
      const job = this.activeJobs.find(j => j.job_id === jobId);
      if (!job) return json(404, { error: { code: 'not_found', message: 'job' } });
      const printer = this.printers.find(p => p.printer_id === job.printer_id)!;
      // The bridge reports the change at once, as a real printer would soon.
      const paused = jobAction === 'pause';
      job.state = paused ? 'paused' : 'printing';
      job.pause_reason = paused ? 'command' : null;
      printer.state = paused ? { kind: 'paused', reason: 'command' } : { kind: 'printing' };
      return json(202, { job });
    }
    const body = JSON.parse(r.body ?? '{}') as { heater?: 'nozzle' | 'bed'; target_c?: number; axes?: string[] };
    const printer = this.printers.find(p => p.printer_id === printerId);
    if (!printer) return json(404, { error: { code: 'not_found', message: 'printer' } });
    const kind = printer.state?.kind;
    if (kind !== 'idle' && kind !== 'paused') {
      return json(403, { error: { code: 'printer_not_idle', message: `the printer is ${kind}; heating, moving and raw G-code need it idle or paused` } });
    }
    if (printerAction === 'home') return json(202, { sent: { type: 'printer.home', axes: body.axes } });
    const heater = body.heater!;
    const target = body.target_c!;
    if (target > this.caps[heater]) {
      return json(403, { error: { code: 'over_cap', message: `${heater} temperature ${target} °C is over the ${this.caps[heater]} °C cap` } });
    }
    return json(202, { sent: { type: 'printer.set_temperature', heater, index: 0, target_c: target } });
  }
}

function printer(id: string, state: PrinterState | null): PrinterRecord {
  return {
    printer_id: id,
    device_id: 'dev_01PC',
    name: id,
    driver: 'marlin_usb',
    connection: { kind: 'usb', port: 'COM3' },
    discovery_key: null,
    state,
    local_settings: null,
    telemetry: null,
  };
}

test('controls: which controls each printer state shows', () => {
  const job = (state: string): JobRecord => ({ job_id: `job_${state}`, name: 'Cube', printer_id: 'prn_a', printer_name: 'A', state });
  const cases: [PrinterState | null, JobRecord[], { pause: boolean; resume: boolean; heatHome: boolean }][] = [
    [{ kind: 'printing' }, [job('printing')], { pause: true, resume: false, heatHome: false }],
    // Printing, but no job of ours on it: nothing to pause.
    [{ kind: 'printing' }, [], { pause: false, resume: false, heatHome: false }],
    [{ kind: 'paused', reason: 'command' }, [job('paused')], { pause: false, resume: true, heatHome: true }],
    [{ kind: 'paused', reason: 'runout' }, [job('paused')], { pause: false, resume: true, heatHome: true }],
    [{ kind: 'idle' }, [], { pause: false, resume: false, heatHome: true }],
    [{ kind: 'idle' }, [job('queued')], { pause: false, resume: false, heatHome: true }],
    [{ kind: 'preparing' }, [], { pause: false, resume: false, heatHome: false }],
    [{ kind: 'busy' }, [], { pause: false, resume: false, heatHome: false }],
    [{ kind: 'offline' }, [], { pause: false, resume: false, heatHome: false }],
    [{ kind: 'error', code: 'E1', message: 'thermal' }, [], { pause: false, resume: false, heatHome: false }],
    [null, [], { pause: false, resume: false, heatHome: false }],
  ];
  for (const [state, jobs, want] of cases) {
    const [t] = controlTargets([printer('prn_a', state)], jobs);
    assert.deepEqual(controlsFor(t), want, JSON.stringify({ state, jobs: jobs.map(j => j.state) }));
  }
});

test('controls: Pause and Resume shown only while printing or paused', async () => {
  const pc = new ControlsPc();
  const { view } = await mountApp({ paired: true, pc });
  // The Mk4 is idle: no job controls.
  await openPrinter(view, 'prn_mk4');
  assert.equal(view.find('pause:prn_mk4'), undefined);
  assert.equal(view.find('resume:prn_mk4'), undefined);
  // The Ender prints job_cube: Pause, no Resume, no heat or home.
  await openPrinter(view, 'prn_ender3');
  assert.equal(textOf(view.find('pause:prn_ender3')), 'Pause');
  assert.equal(view.find('pause:prn_ender3')?.props.accessibilityLabel, 'Pause 20 mm cube');
  assert.equal(view.find('resume:prn_ender3'), undefined);
  assert.equal(view.find('controls:prn_ender3:manual'), undefined);

  await press(view.find('pause:prn_ender3'));
  assert.deepEqual(pc.actions.map(r => `${r.method} ${r.path}`), ['POST /v1/jobs/job_cube/pause']);
  assert.match(textOf(view.find('controls:prn_ender3:status')), /Pause sent to Ender 3/);
  // Paused now: Resume, and the manual controls.
  assert.equal(view.find('pause:prn_ender3'), undefined);
  assert.equal(textOf(view.find('resume:prn_ender3')), 'Resume');
  assert.equal(view.find('resume:prn_ender3')?.props.accessibilityLabel, 'Resume 20 mm cube');
  assert.ok(view.find('controls:prn_ender3:manual'));

  await press(view.find('resume:prn_ender3'));
  assert.deepEqual(pc.actions.map(r => r.path).slice(-1), ['/v1/jobs/job_cube/resume']);
  assert.ok(view.find('pause:prn_ender3'));
  assert.equal(view.find('resume:prn_ender3'), undefined);
  // The person's own buttons: nothing went through the Assistant.
  assert.equal(pc.framesFromApp.length, 0);
  await view.unmount();
});

test('controls: no Pause without a job the PC lists', async () => {
  // The base fake PC has no job list: the printing Ender shows no Pause.
  const { view, pc } = await mountApp({ paired: true, pc: new FakePc() });
  await openPrinter(view, 'prn_ender3');
  assert.equal(view.find('pause:prn_ender3'), undefined);
  await openPrinter(view, 'prn_mk4');
  assert.ok(view.find('controls:prn_mk4:manual'), 'the idle Mk4 still has heat and home');
  assert.equal(pc.actions.length, 0);
  await view.unmount();
});

test('controls: heat and home shown only while idle or paused', async () => {
  const pc = new ControlsPc();
  pc.printers[1].state = { kind: 'busy' };
  const a = await mountApp({ paired: true, pc });
  await openPrinter(a.view, 'prn_ender3');
  assert.equal(a.view.find('controls:prn_ender3:manual'), undefined, 'printing');
  await openPrinter(a.view, 'prn_mk4');
  assert.equal(a.view.find('controls:prn_mk4:manual'), undefined, 'busy');
  await a.view.unmount();

  for (const state of [{ kind: 'idle' }, { kind: 'paused', reason: 'panel' }] as PrinterState[]) {
    const pc2 = new ControlsPc();
    pc2.printers[1].state = state;
    const { view } = await mountApp({ paired: true, pc: pc2 });
    await openPrinter(view, 'prn_mk4');
    assert.ok(view.find('controls:prn_mk4:manual'), state.kind);
    assert.ok(view.find('controls:prn_mk4:bed:input'));
    assert.ok(view.find('controls:prn_mk4:nozzle:input'));
    assert.ok(view.find('home:prn_mk4'));
    await view.unmount();
  }
});

test('controls: a refusal shows its reason', async () => {
  const pc = new ControlsPc();
  const { view } = await mountApp({ paired: true, pc });
  await openPrinter(view, 'prn_mk4');

  // No cap in the app: 300 °C is sent, and the server's refusal is shown as it is.
  await fire(view.find('controls:prn_mk4:nozzle:input'), 'onChangeText', '300');
  await press(view.find('controls:prn_mk4:nozzle:set'));
  const sent = pc.actions.filter(r => r.path === '/v1/printers/prn_mk4/temperature');
  assert.equal(sent.length, 1);
  assert.deepEqual(JSON.parse(sent[0].body ?? '{}'), { heater: 'nozzle', target_c: 300 });
  assert.equal(textOf(view.find('controls:prn_mk4:status')), 'nozzle temperature 300 °C is over the 260 °C cap');

  // Within the cap: sent.
  await fire(view.find('controls:prn_mk4:bed:input'), 'onChangeText', '60');
  await press(view.find('controls:prn_mk4:bed:set'));
  assert.equal(textOf(view.find('controls:prn_mk4:status')), 'Bed target 60 °C sent to Workshop Mk4.');
  // Off is 0.
  await press(view.find('controls:prn_mk4:nozzle:off'));
  assert.deepEqual(JSON.parse(pc.actions.at(-1)?.body ?? '{}'), { heater: 'nozzle', target_c: 0 });
  assert.match(textOf(view.find('controls:prn_mk4:status')), /Nozzle heater off sent/);
  // Home all.
  await press(view.find('home:prn_mk4'));
  assert.equal(pc.actions.at(-1)?.path, '/v1/printers/prn_mk4/home');
  assert.deepEqual(JSON.parse(pc.actions.at(-1)?.body ?? '{}'), { axes: ['x', 'y', 'z'] });
  assert.equal(textOf(view.find('controls:prn_mk4:status')), 'Home sent to Workshop Mk4.');

  // Not a number: said locally, nothing sent.
  const before = pc.actions.length;
  await fire(view.find('controls:prn_mk4:bed:input'), 'onChangeText', 'hot');
  await press(view.find('controls:prn_mk4:bed:set'));
  assert.equal(pc.actions.length, before);
  assert.match(textOf(view.find('controls:prn_mk4:status')), /Enter a temperature in °C/);

  // A printer that changed state meanwhile: the server's reason again.
  pc.printers[1].state = { kind: 'printing' };
  await press(view.find('home:prn_mk4'));
  assert.match(textOf(view.find('controls:prn_mk4:status')), /need it idle or paused/);
  assert.equal(pc.framesFromApp.length, 0);
  await view.unmount();
});
