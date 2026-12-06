// The status words and the frame's logic (app-ui.md): moved here from
// apps/mobile with the code, so the phone and the window say the same thing.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { PauseReason, PrinterState, Telemetry } from '@refab/protocol';
import type { JobRecord } from '../src/api/pending.ts';
import type { DeviceRecord, PrinterRecord, PrinterSettingsDoc } from '../src/api/types.ts';
import {
  approvalsWaiting,
  chipOf,
  groupJobs,
  isFinal,
  JOB_GROUPS,
  jobsCount,
  loadFrame,
  printerJobs,
  printerLine,
  printersCount,
  printersNeedingYou,
  recentPrints,
  routingNote,
  stateText,
  stopPlan,
  suggestions,
} from '../src/status/frame.ts';
import type { FrameReader } from '../src/status/frame.ts';
import { readPrinterProfile } from '../src/status/profile.ts';
import {
  agoLabel,
  approvalLabel,
  chipStatus,
  isActive,
  lastSeenLabel,
  leftLabel,
  stateOf,
  stripItem,
} from '../src/status/strip.ts';
import type { StripItem } from '../src/status/strip.ts';

const NOW_S = 1_900_000_000;

const PAUSE_REASONS: readonly PauseReason[] = ['command', 'runout', 'thermal', 'error', 'failed_print', 'interrupted', 'panel'];

/** Every printer state the protocol has, every pause reason included. */
const PRINTER_STATES: readonly PrinterState[] = [
  { kind: 'offline' },
  { kind: 'idle' },
  { kind: 'preparing' },
  { kind: 'printing' },
  ...PAUSE_REASONS.map(reason => ({ kind: 'paused', reason }) as const),
  { kind: 'finishing' },
  { kind: 'error', code: 'E_THERMAL_RUNAWAY', message: 'Heater ran away' },
  { kind: 'busy' },
];

/** Every job state of job-lifecycle.md. */
const JOB_STATES = [
  'draft', 'slicing', 'ready', 'queued', 'awaiting_approval', 'delivering', 'awaiting_bed_clear',
  'starting', 'printing', 'paused', 'completed', 'failed', 'cancelled', 'not_delivered',
] as const;

function job(id: string, state: string, extra: Partial<JobRecord> = {}): JobRecord {
  return { job_id: id, name: `Part ${id}`, printer_id: 'prn_a', printer_name: 'Ender 3', state, ...extra };
}

function item(extra: Partial<StripItem>): StripItem {
  return {
    printerId: 'prn_a', name: 'Ender 3', stateLabel: 'Ready', tone: 'ready', lastSeenAt: NOW_S, lastSeenLabel: 'Last seen just now',
    online: true, approvalMode: 'always_ask', pcAllowsAutoApprove: false, approvalLabel: 'Always ask me', word: 'Ready',
    mark: 'ready', active: false, ...extra,
  };
}

function printer(state: PrinterState | null, telemetry: Telemetry | null = null): PrinterRecord {
  return {
    printer_id: 'prn_a', device_id: 'dev_a', name: 'Ender 3', driver: 'marlin_usb', connection: { kind: 'usb', port: 'COM3' },
    discovery_key: null, state, local_settings: { allow_auto_approve: false }, telemetry,
  };
}

const DEVICE: DeviceRecord = { device_id: 'dev_a', name: 'PC', online: true, last_seen_at: NOW_S, revoked: false, config_version: 1 };

test('status_words_never_show_state_names', () => {
  const RAW = new Set<string>([...JOB_STATES, ...PAUSE_REASONS, ...PRINTER_STATES.map(s => s.kind), 'usb', 'network', 'always_ask', 'auto_approve']);
  const ID = /\b(prn|job|apr|dev|ph|pho|usr)_[A-Za-z0-9]+/;
  const SNAKE = /\b[a-z]+_[a-z_]+\b/;
  const CODE = /\bE_[A-Z_]+\b/;
  const words: { where: string; text: string }[] = [];
  const add = (where: string, text: string | undefined): void => {
    if (text !== undefined) words.push({ where, text });
  };

  // Job states, and one the app does not know yet.
  for (const s of [...JOB_STATES, 'some_new_state']) add(`stateText(${s})`, stateText(s));
  for (const g of JOB_GROUPS) add(`group ${g.id}`, g.label);
  add('jobsCount', jobsCount(JOB_STATES.map((s, i) => job(`job_${i}`, s))).line);
  add('jobsCount(null)', jobsCount(null).line);
  add('jobsCount([])', jobsCount([]).line);

  // Printer states, online and not, with and without heaters on.
  const hot: Telemetry = { temps: [{ heater: 'nozzle', actual_c: 180, target_c: 200 }], progress_pct: 42, eta_s: 2280 };
  for (const state of [...PRINTER_STATES, null]) {
    for (const online of [true, false]) {
      for (const t of [null, hot]) {
        const where = `${state?.kind ?? 'none'}${state?.kind === 'paused' ? `:${state.reason}` : ''} online=${online} heating=${!!t}`;
        add(`stateOf ${where}`, stateOf(state, online).label);
        add(`chipStatus ${where}`, chipStatus(state, online, t).word);
        const device = { ...DEVICE, online };
        const it = stripItem(printer(state, t), device, undefined, NOW_S);
        for (const needs of [new Set<string>(), new Set(['prn_a'])]) {
          add(`chipOf ${where}`, chipOf(it, needs).word);
          add(`printerLine ${where}`, printerLine(it, needs, NOW_S));
        }
        add(`approvalLabel ${where}`, it.approvalLabel);
        add(`lastSeenLabel ${where}`, it.lastSeenLabel);
        add(`temps ${where}`, it.temps);
      }
    }
  }
  for (const mode of ['always_ask', 'auto_approve', null] as const) {
    for (const pc of [true, false, null]) add(`approvalLabel ${mode} ${pc}`, approvalLabel(mode, pc));
  }
  add('printersCount', printersCount([item({}), item({ printerId: 'prn_b', mark: 'offline' })]));
  add('printersCount([])', printersCount([]));
  for (const s of suggestions([], null)) add('suggestion', s.text);
  for (const s of suggestions([item({ mark: 'printing' })], null, true)) add('suggestion', s.text);
  for (const w of approvalsWaiting([job('job_1', 'awaiting_approval', { approval_request_id: 'apr_1', printer_name: null })])) {
    add('approval printer', w.printerName);
  }
  for (const f of readPrinterProfile({ ...printer(null), connection: { kind: 'network', host: '192.168.1.30' } }, undefined)) {
    add(`profile ${f.id}`, `${f.label} ${f.value}`);
  }

  assert.ok(words.length > 300, `${words.length} words checked`);
  for (const { where, text } of words) {
    assert.ok(!RAW.has(text.trim()), `${where}: "${text}" is a raw state name`);
    assert.doesNotMatch(text, ID, `${where}: "${text}" shows an ID`);
    assert.doesNotMatch(text, SNAKE, `${where}: "${text}" shows a raw name`);
    assert.doesNotMatch(text, CODE, `${where}: "${text}" shows a code`);
  }
});

test('an_offline_printer_shows_its_own_last_seen_and_old_readings', () => {
  // The PC answers now, but the printer itself last answered an hour ago.
  const t: Telemetry = { temps: [{ heater: 'nozzle', actual_c: 21.2, target_c: 0 }, { heater: 'bed', actual_c: 20.6, target_c: 0 }] };
  const offline = { ...printer({ kind: 'offline' }, t), seen_at: NOW_S - 3600 };
  const it = stripItem(offline, DEVICE, undefined, NOW_S);
  assert.equal(it.online, false);
  assert.equal(it.lastSeenAt, NOW_S - 3600);
  assert.equal(it.lastSeenLabel, 'Last seen 1 h ago');
  assert.equal(printerLine(it, new Set(), NOW_S), 'Offline · 1 h ago');
  assert.equal(it.temps, 'Last reading Nozzle 21 °C · Bed 21 °C, 1 h ago');
  assert.equal(it.nozzle, undefined);
  assert.equal(it.bed, undefined);
  // Online, the same readings are current.
  const on = stripItem({ ...printer({ kind: 'idle' }, t), seen_at: NOW_S }, DEVICE, undefined, NOW_S);
  assert.equal(on.temps, 'Nozzle 21 °C · Bed 21 °C');
  assert.deepEqual(on.nozzle, { actual: 21, target: undefined });
  // A server without seen_at: the PC's time.
  const old = stripItem(printer({ kind: 'offline' }, t), { ...DEVICE, last_seen_at: NOW_S - 120 }, undefined, NOW_S);
  assert.equal(old.lastSeenAt, NOW_S - 120);
});

test('status: labels (moved from apps/mobile)', () => {
  assert.equal(approvalLabel('auto_approve', true), 'Auto-approve');
  assert.equal(approvalLabel('auto_approve', false), 'Auto-approve, but off on the PC');
  assert.equal(approvalLabel('always_ask', true), 'Always ask me');
  assert.equal(approvalLabel(null, null), 'Not known yet');
  assert.equal(lastSeenLabel(null, false, NOW_S), 'Never seen');
  assert.equal(lastSeenLabel(NOW_S - 5, true, NOW_S), 'Last seen just now');
  assert.equal(lastSeenLabel(NOW_S - 7200, false, NOW_S), 'Last seen 2 h ago');
  assert.equal(lastSeenLabel(NOW_S - 3 * 86400, false, NOW_S), 'Last seen 3 d ago');
  assert.deepEqual(stateOf({ kind: 'paused', reason: 'runout' }, true), { label: 'Paused: filament ran out', tone: 'attention' });
  assert.deepEqual(stateOf({ kind: 'idle' }, false), { label: 'Offline: the PC is not connected', tone: 'offline' });
  assert.equal(agoLabel(NOW_S - 300, NOW_S), '5 min ago');
  assert.equal(leftLabel(2280), '38 min left');
  assert.equal(leftLabel(3900), '1 h 5 min left');
  assert.equal(leftLabel(undefined), undefined);
});

test('status: the chip is a mark and one word; a fault pause needs a person', () => {
  assert.deepEqual(chipStatus({ kind: 'printing' }, true, { temps: [], progress_pct: 41.6 }), { word: '42%', mark: 'printing' });
  assert.deepEqual(chipStatus({ kind: 'paused', reason: 'command' }, true, null), { word: 'Paused', mark: 'busy' });
  assert.deepEqual(chipStatus({ kind: 'paused', reason: 'runout' }, true, null), { word: 'Needs you', mark: 'needs_you' });
  assert.deepEqual(chipStatus({ kind: 'idle' }, true, { temps: [{ heater: 'bed', actual_c: 30, target_c: 60 }] }), { word: 'Heating', mark: 'busy' });
  assert.deepEqual(chipStatus({ kind: 'idle' }, false, null), { word: 'Offline', mark: 'offline' });
  assert.deepEqual(chipStatus(null, true, null), { word: 'Offline', mark: 'offline' });
  // A job waiting on the printer: `Needs you`, unless the printer is offline.
  assert.deepEqual(chipOf(item({}), new Set(['prn_a'])), { word: 'Needs you', mark: 'needs_you' });
  assert.deepEqual(chipOf(item({ word: 'Offline', mark: 'offline' }), new Set(['prn_a'])), { word: 'Offline', mark: 'offline' });
});

test('status: active printers and what Stop does', () => {
  assert.equal(isActive({ kind: 'printing' }, null), true);
  assert.equal(isActive({ kind: 'paused', reason: 'command' }, null), true);
  assert.equal(isActive({ kind: 'preparing' }, null), true);
  assert.equal(isActive({ kind: 'idle' }, { temps: [{ heater: 'nozzle', actual_c: 25, target_c: 200 }] }), true);
  assert.equal(isActive({ kind: 'idle' }, { temps: [{ heater: 'nozzle', actual_c: 25, target_c: 0 }] }), false);
  assert.equal(isActive(null, null), false);

  assert.deepEqual(stopPlan([]), { kind: 'none' });
  assert.deepEqual(stopPlan([item({ active: true }), item({ printerId: 'prn_b' })]), { kind: 'one', printerId: 'prn_a', name: 'Ender 3' });
  assert.deepEqual(stopPlan([item({}), item({ printerId: 'prn_b' })]), { kind: 'sheet' });
  assert.deepEqual(stopPlan([item({ active: true }), item({ printerId: 'prn_b', active: true })]), { kind: 'sheet' });
});

test('status: the approval list is oldest first, and only jobs with an open request', () => {
  const jobs = [
    job('job_3', 'awaiting_approval', { approval_request_id: 'apr_3', created_at: '2026-12-03T10:03:00Z' }),
    job('job_2', 'awaiting_approval', { approval_request_id: null, created_at: '2026-12-03T10:02:00Z' }),
    job('job_1', 'awaiting_approval', { approval_request_id: 'apr_1', created_at: '2026-12-03T10:01:00Z' }),
    job('job_0', 'printing'),
  ];
  assert.deepEqual(approvalsWaiting(jobs).map(w => w.approvalRequestId), ['apr_1', 'apr_3']);
  // Without times, the API's newest-first order is reversed.
  const untimed = [job('job_b', 'awaiting_approval', { approval_request_id: 'apr_b' }), job('job_a', 'awaiting_approval', { approval_request_id: 'apr_a' })];
  assert.deepEqual(approvalsWaiting(untimed).map(w => w.jobId), ['job_a', 'job_b']);
  assert.deepEqual(approvalsWaiting(null), []);
  assert.deepEqual([...printersNeedingYou([...jobs, job('job_4', 'awaiting_bed_clear', { printer_id: 'prn_b' })])].sort(), ['prn_a', 'prn_b']);
});

test('status: jobs grouped, a printer\'s queue in order, recent prints', () => {
  const jobs = JOB_STATES.map((s, i) => job(`job_${i}`, s));
  assert.deepEqual(groupJobs(jobs).map(g => g.label), ['Waiting for approval', 'Active', 'Up next', 'Finished']);
  assert.equal(groupJobs([job('j', 'something_new')])[0].label, 'Active');
  assert.equal(isFinal('completed'), true);
  assert.equal(isFinal('printing'), false);
  const { running, queued } = printerJobs([
    job('job_q2', 'queued', { queue_position: 2 }),
    job('job_q1', 'queued', { queue_position: 1 }),
    job('job_r', 'printing'),
    job('job_d', 'draft'),
  ]);
  assert.deepEqual(running.map(j => j.job_id), ['job_r']);
  assert.deepEqual(queued.map(j => j.job_id), ['job_q1', 'job_q2', 'job_d']);
  assert.deepEqual(recentPrints([job('a', 'completed'), job('b', 'printing'), job('c', 'failed')]).map(j => j.job_id), ['a', 'c']);
  assert.deepEqual(jobsCount([job('a', 'printing'), job('b', 'awaiting_approval'), job('c', 'queued')]), { line: '1 printing · 1 waiting · 1 up next', badge: 1 });
});

test('status: routing in words: picked, moved, waiting for a printer', () => {
  assert.equal(routingNote(job('a', 'queued')), undefined);
  assert.equal(routingNote(job('a', 'queued', { routing: 'fixed', routed: null })), undefined);
  const picked = { at: '2026-12-02T15:00:00Z', from_printer_id: null, reason: 'picked' };
  assert.equal(routingNote(job('a', 'ready', { routing: 'best', routed: picked })), 'Picked for you');
  const moved = { at: '2026-12-02T15:00:00Z', from_printer_id: 'prn_a' as never, reason: 'printer_offline' };
  assert.equal(routingNote(job('a', 'awaiting_approval', { routing: 'best', routed: moved, routed_from_name: 'Ender 3' })), 'Moved from Ender 3');
  assert.equal(routingNote(job('a', 'awaiting_approval', { routing: 'best', routed: moved, routed_from_name: null })), 'Moved from a removed printer');
  assert.equal(routingNote(job('a', 'queued', { routing: 'best', routed: picked, waiting_for: 'printer' })), 'Waiting for a printer');
});

test('status: suggestions follow what exists', () => {
  assert.deepEqual(suggestions([], []).map(s => s.text), ['Add my printer', 'Print a file', 'Design something new']);
  assert.deepEqual(suggestions([item({ mark: 'printing' })], []).map(s => s.text), ['How is my print going?', 'Print a file', 'Design something new']);
  assert.deepEqual(suggestions([item({})], []).map(s => s.text), ['Print a file', 'Check my printer', 'Design something new']);
  assert.deepEqual(suggestions([item({})], [], true).map(s => s.text), ['Print a file', 'Make a part from photos', 'Design something new']);
});

test('status: the frame loads from the API alone; a failed read leaves its part unknown', async () => {
  const settings: PrinterSettingsDoc = {
    scope: 'printer', id: 'prn_a', version: 1, layer: {}, violations: [],
    resolved: { approval_mode: 'auto_approve', safety: { max_nozzle_c: 260, max_bed_c: 100, require_bed_clear: true }, auto_approve: { bed_clear_ack: null } },
    local: { allow_auto_approve: true },
  };
  const reader: FrameReader = {
    listPrinters: async () => [printer({ kind: 'idle' })],
    listDevices: async () => [DEVICE],
    getPrinterSettings: async () => settings,
    listActiveJobs: async () => {
      throw new Error('no jobs');
    },
    getKillSwitch: async () => ({ engaged: true }),
  };
  const frame = await loadFrame(reader, NOW_S);
  assert.equal(frame.items[0].word, 'Ready');
  assert.equal(frame.items[0].approvalLabel, 'Auto-approve');
  assert.equal(frame.jobs, null);
  assert.deepEqual(frame.killSwitch, { engaged: true });
  assert.equal(frame.settings.get('prn_a'), settings);
});
