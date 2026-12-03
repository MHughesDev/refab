// Auto-approve's form, its one change and the turned-off line (M2-06).

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { ackWords, limitsChange, limitsForm, turnedOffLine } from '../src/api/auto-approve.ts';
import { RefabApi } from '../src/api/client.ts';
import type { ApiRequest } from '../src/api/transport.ts';

test('auto_approve_ack_words_are_exact', () => {
  assert.equal(
    ackWords('Ender 3'),
    "I'm responsible for keeping the bed of Ender 3 clear. Refab may start prints on it without asking me, within these limits.",
  );
});

test('auto_approve_limits_round_trip', () => {
  const form = limitsForm({
    allowed_agents: ['agt_1'],
    materials: ['PLA', 'PETG'],
    max_nozzle_c: 220,
    max_bed_c: null,
    max_duration_s: 7200,
    allowed_hours: { start: '22:00', end: '06:00' },
    max_jobs_per_day: 3,
    bed_clear_ack: null,
  });
  assert.deepEqual(form, {
    agents: ['agt_1'],
    materials: 'PLA, PETG',
    maxNozzleC: '220',
    maxBedC: '',
    maxDurationMin: '120',
    hoursFrom: '22:00',
    hoursTo: '06:00',
    perDay: '3',
  });
  const out = limitsChange(form);
  assert.ok('change' in out);
  assert.deepEqual(out.change.set, {
    'auto_approve.allowed_agents': ['agt_1'],
    'auto_approve.materials': ['PLA', 'PETG'],
    'auto_approve.max_nozzle_c': 220,
    'auto_approve.max_duration_s': 7200,
    'auto_approve.allowed_hours': { start: '22:00', end: '06:00' },
    'auto_approve.max_jobs_per_day': 3,
  });
  assert.deepEqual(out.change.unset, ['auto_approve.max_bed_c']);
  // Never the acknowledgment or the mode: the caller adds those.
  assert.ok(!('auto_approve.bed_clear_ack' in out.change.set));
  assert.ok(!('approval_mode' in out.change.set));
});

test('auto_approve_limits_defaults_and_refusals', () => {
  const empty = limitsForm(undefined);
  assert.equal(empty.perDay, '5');
  const out = limitsChange(empty);
  assert.ok('change' in out);
  assert.deepEqual(out.change.set['auto_approve.materials'], []);
  assert.deepEqual(out.change.unset.sort(), [
    'auto_approve.allowed_hours',
    'auto_approve.max_bed_c',
    'auto_approve.max_duration_s',
    'auto_approve.max_nozzle_c',
  ]);
  for (const bad of [
    { perDay: '0' },
    { perDay: '101' },
    { perDay: '' },
    { maxNozzleC: 'hot' },
    { maxDurationMin: '1.5' },
    { hoursFrom: '22:00', hoursTo: '' },
    { hoursFrom: '25:00', hoursTo: '06:00' },
  ]) {
    assert.ok('error' in limitsChange({ ...empty, ...bad }), JSON.stringify(bad));
  }
});

test('auto_approve_turned_off_line_only_while_the_version_stands', () => {
  const entries = [
    { action: 'job.started', detail: {} },
    { action: 'auto_approve.turned_off', detail: { reason: 'stopped', version: 7 } },
  ];
  assert.equal(turnedOffLine(entries, 7), 'Turned off: the print was stopped.');
  assert.equal(turnedOffLine(entries, 8), null);
  assert.equal(turnedOffLine([], 7), null);
});

test('auto_approve_reads_grants_and_system_activity', async () => {
  const sent: ApiRequest[] = [];
  const api = new RefabApi({
    async request(r) {
      sent.push(r);
      const body = r.path.startsWith('/v1/grants')
        ? { grants: [{ agent_id: 'agt_1', name: 'Claude Desktop', kind: 'mcp', revoked: false, suspended: false }] }
        : { activity: [], next_before: null };
      return { status: 200, body: JSON.stringify(body) };
    },
  });
  assert.equal((await api.listGrants())[0]?.name, 'Claude Desktop');
  assert.deepEqual(await api.listSystemActivity('prn_1' as never), []);
  assert.deepEqual(
    sent.map(r => `${r.method} ${r.path}`),
    ['GET /v1/grants', 'GET /v1/activity?printer_id=prn_1&actor=system&limit=20'],
  );
});
