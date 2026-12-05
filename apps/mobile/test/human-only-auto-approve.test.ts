// The phone's auto-approve section reaches the PC as one change by the
// person (M2-06; app-ui.md, "Per-printer settings (M2)"): the mode, every
// limit and the acknowledgment together, with the server's clock; and the
// read names the grants and says why the system last turned it off.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { RefabHumanOnlyApi } from '../src/api/human-only.ts';
import type { RefabClient } from '../src/api/client.ts';

function doc(mode: string, version: number) {
  return {
    scope: 'printer',
    id: 'prn_1',
    version,
    layer: {},
    resolved: {
      approval_mode: mode,
      safety: { max_nozzle_c: 250, max_bed_c: 100, require_bed_clear: true },
      auto_approve: { bed_clear_ack: null, allowed_agents: ['agt_2'], materials: ['PLA'], max_jobs_per_day: 4 },
    },
    violations: [],
    local: { allow_auto_approve: true },
  };
}

function fakeClient(mode: string, version: number) {
  const changes: unknown[] = [];
  const client = {
    getPrinterSettings: async () => doc(mode, version),
    getPrinter: async () => ({ printer_id: 'prn_1', name: 'Ender 3' }),
    listGrants: async () => [
      { agent_id: 'agt_2', name: 'Claude Desktop', kind: 'mcp', revoked: false, suspended: false },
      { agent_id: 'agt_1', name: 'assistant', kind: 'assistant', revoked: false, suspended: false },
      { agent_id: 'agt_3', name: 'Old', kind: 'mcp', revoked: true, suspended: false },
    ],
    listSystemActivity: async () => [
      { activity_id: 'act_1', at: 1, action: 'auto_approve.turned_off', printer_id: 'prn_1', detail: { reason: 'stopped', version: 9 } },
    ],
    me: async () => ({ user_id: 'usr_phone' }),
    changePrinterSettings: async (_id: string, change: unknown) => {
      changes.push(change);
      return {};
    },
  } as unknown as RefabClient;
  return { client, changes };
}

test('auto_approve_settings_read_names_grants_and_the_turn_off', async () => {
  const { client } = fakeClient('always_ask', 9);
  const view = await new RefabHumanOnlyApi(client).getPrinterSettings('prn_1');
  assert.deepEqual(view.agents, [
    { id: 'agt_1', name: 'Refab Assistant' },
    { id: 'agt_2', name: 'Claude Desktop' },
  ]);
  assert.deepEqual(view.limits?.agents, ['agt_2']);
  assert.equal(view.limits?.perDay, '4');
  assert.equal(view.turnedOff, 'Turned off: the print was stopped.');
  // Once anyone changed the settings since, the line goes.
  const later = await new RefabHumanOnlyApi(fakeClient('always_ask', 10).client).getPrinterSettings('prn_1');
  assert.equal(later.turnedOff, null);
});

test('auto_approve_save_is_one_change_with_the_limits_and_the_ack', async () => {
  const { client, changes } = fakeClient('always_ask', 9);
  await new RefabHumanOnlyApi(client).saveSettings('prn_1', {
    section: 'approval_mode',
    approvalMode: 'auto_approve',
    standingBedClearAck: true,
    maxJobsPerDay: 4,
    limits: {
      // A limits change can never smuggle in the mode or the acknowledgment.
      set: { 'auto_approve.materials': ['PLA'], 'auto_approve.bed_clear_ack': { at: '2020-01-01T00:00:00Z' }, 'auto_approve.max_jobs_per_day': 4 },
      unset: ['auto_approve.max_bed_c'],
    },
  });
  assert.deepEqual(changes, [
    {
      set: {
        approval_mode: 'auto_approve',
        'auto_approve.bed_clear_ack': { user: 'usr_phone', printer: 'prn_1' },
        'auto_approve.materials': ['PLA'],
        'auto_approve.max_jobs_per_day': 4,
      },
      unset: ['auto_approve.max_bed_c'],
      base_version: 9,
    },
  ]);
  // Without the tick, nothing is sent.
  await assert.rejects(
    new RefabHumanOnlyApi(client).saveSettings('prn_1', { section: 'approval_mode', approvalMode: 'auto_approve', standingBedClearAck: false }),
  );
  assert.equal(changes.length, 1);
});
