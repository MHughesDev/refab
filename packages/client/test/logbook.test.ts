// The logbook reader (printers-api.md, "Logbook" and "Set-up changes, Undo,
// confirming and proposals"): the requests it makes, and the plain words
// the phone and the window show (printer-logbook.md; app-ui.md, part 6).

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { RefabApi } from '../src/api/client.ts';
import type { LogEntry, Proposal, SettingsMark } from '../src/api/logbook.ts';
import type { ApiRequest, ApiTransport } from '../src/api/transport.ts';
import type { PrinterProfile, PrinterRecord } from '../src/api/types.ts';
import {
  agentMark,
  changeWords,
  deleteAsksFirst,
  dueLines,
  entrySourceWords,
  keyWords,
  logLine,
  openQuestion,
  proposalReasonWords,
  resolvedAt,
  turnsOnAutoApprove,
  unconfirmedAgentKeys,
  valueWords,
} from '../src/status/logbook.ts';
import { factSourceWords, readPrinterProfile } from '../src/status/profile.ts';

const NOW = 1_900_000_000;

function recorder(body: unknown = {}) {
  const sent: ApiRequest[] = [];
  const transport: ApiTransport = {
    async request(r) {
      sent.push(r);
      return { status: 200, body: JSON.stringify(body) };
    },
  };
  return { sent, api: new RefabApi(transport) };
}

export function entry(over: Partial<LogEntry> = {}): LogEntry {
  return {
    entry_id: 'pev_1',
    printer_id: 'prn_1',
    at: NOW - 7200,
    recorded_at: NOW - 7200,
    kind: 'note',
    text: '',
    source: 'person',
    author: { kind: 'person', id: 'phone:pho_1', name: 'Phone' },
    detected: null,
    question: null,
    answer: null,
    changes: [],
    edited: null,
    ...over,
  };
}

test('logbook client: each route, its method and body', async () => {
  const { sent, api } = recorder({ entries: [], counters: {}, due: [], next_before: null, entry: {}, proposal: {}, proposals: [], marks: {} });
  await api.getPrinterLog('prn_1');
  await api.getPrinterLog('prn_1', { kinds: ['levelled', 'note'], sources: ['person'], openQuestions: true, before: 'pev_9', limit: 200 });
  await api.addLogEntry('prn_1', { kind: 'levelled', text: 'Paper test', at: NOW - 60 });
  await api.editLogEntry('prn_1', 'pev_2', { text: 'Fixed' });
  await api.deleteLogEntry('prn_1', 'pev_2');
  await api.answerLogEntry('prn_1', 'pev_3', 'yes');
  await api.undoPrinterVersion('prn_1', 7);
  await api.confirmPrinterValues('prn_1', { keys: ['machine.nozzle_diameter_mm'], version: 8 });
  await api.listProposals({ printerId: 'prn_1' });
  await api.getProposal('spr_1');
  await api.dismissProposal('spr_1');
  await api.changePrinterSettings('prn_1', { set: { 'machine.nozzle_diameter_mm': 0.6 }, base_version: 4, proposal_id: 'spr_1' });
  assert.deepEqual(
    sent.map(r => `${r.method} ${r.path}${r.body ? ` ${r.body}` : ''}`),
    [
      'GET /v1/printers/prn_1/log',
      'GET /v1/printers/prn_1/log?kind=levelled&kind=note&source=person&open_questions=true&before=pev_9&limit=200',
      'POST /v1/printers/prn_1/log {"kind":"levelled","text":"Paper test","at":1899999940}',
      'PATCH /v1/printers/prn_1/log/pev_2 {"text":"Fixed"}',
      'DELETE /v1/printers/prn_1/log/pev_2',
      'POST /v1/printers/prn_1/log/pev_3/answer {"answer":"yes"}',
      'POST /v1/settings/printer/prn_1/versions/7/undo {}',
      'POST /v1/settings/printer/prn_1/confirm {"keys":["machine.nozzle_diameter_mm"],"version":8}',
      'GET /v1/settings/proposals?printer_id=prn_1',
      'GET /v1/settings/proposals/spr_1',
      'POST /v1/settings/proposals/spr_1/dismiss {}',
      'PATCH /v1/settings/printer/prn_1 {"set":{"machine.nozzle_diameter_mm":0.6},"base_version":4,"proposal_id":"spr_1"}',
    ],
  );
});

test('logbook words: sources, kinds, changes and questions in plain words', () => {
  assert.equal(entrySourceWords(entry()), 'You');
  assert.equal(entrySourceWords(entry({ source: 'told', author: { kind: 'agent', id: 'agt_1', name: 'Assistant' } })), 'You, told the Assistant');
  assert.equal(entrySourceWords(entry({ source: 'told', author: { kind: 'agent', id: 'agt_2', name: 'Claude Desktop' } })), 'You, told Claude Desktop');
  assert.equal(entrySourceWords(entry({ source: 'detected', author: { kind: 'detection', id: 'detection', name: 'Detected' } })), 'Detected');
  assert.equal(entrySourceWords(entry({ source: 'suggested', author: { kind: 'agent', id: 'agt_1', name: 'Assistant' } })), 'The Assistant thinks');
  assert.equal(entrySourceWords(entry({ source: 'suggested', author: { kind: 'agent', id: 'agt_2', name: 'Claude Desktop' } })), 'Claude Desktop thinks');

  assert.equal(changeWords({ key: 'machine.nozzle_diameter_mm', before: 0.4, after: 0.6 }), 'Nozzle 0.4 → 0.6 mm');
  assert.equal(changeWords({ key: 'machine.nozzle_material', before: 'brass', after: 'hardened_steel' }), 'Nozzle material Brass → Hardened steel');
  assert.equal(changeWords({ key: 'machine.leveling', before: null, after: 'mesh' }), 'Bed levelling Not set → Mesh');
  assert.equal(keyWords('machine.some_new_thing_mm'), 'Some new thing');
  assert.equal(valueWords('approval_mode', 'auto_approve'), 'Auto-approve');
  assert.equal(valueWords('machine.build_volume_mm', { x: 220, y: 220, z: 250 }), '220 × 220 × 250 mm');

  const changed = entry({
    kind: 'nozzle_changed',
    text: '0.6 hardened',
    source: 'told',
    author: { kind: 'agent', id: 'agt_1', name: 'Assistant' },
    changes: [
      { version: 5, key: 'machine.nozzle_diameter_mm', before: 0.4, after: 0.6, undone: false },
      { version: 5, key: 'machine.nozzle_material', before: 'brass', after: 'hardened_steel', undone: false },
    ],
  });
  assert.deepEqual(logLine(changed, NOW), {
    entryId: 'pev_1',
    kind: 'Nozzle changed',
    text: '0.6 hardened',
    meta: '2 h ago · You, told the Assistant',
    question: undefined,
    changes: [{ version: 5, undone: false, lines: ['Nozzle 0.4 → 0.6 mm', 'Nozzle material Brass → Hardened steel'] }],
  });
  assert.equal(deleteAsksFirst(changed), true);
  assert.equal(deleteAsksFirst({ changes: changed.changes.map(c => ({ ...c, undone: true })) }), false);

  // A question shows until it is answered, for 30 days.
  const asked = entry({ source: 'detected', question: { text: 'Did you relevel?', yes_kind: 'levelled' } });
  assert.equal(openQuestion(asked, NOW), 'Did you relevel?');
  assert.equal(openQuestion({ ...asked, answer: { answer: 'no', by: asked.author, at: NOW } }, NOW), undefined);
  assert.equal(openQuestion({ ...asked, recorded_at: NOW - 31 * 86400 }, NOW), undefined);

  assert.deepEqual(dueLines({ due: ['relevel', 'nozzle'], counters: { prints_since_levelling: 52, nozzle_hours: 210.4, prints_since_nozzle_change: null, days_since_cleaned: null } }), [
    'Relevel due · 52 prints',
    'Nozzle check due · 210 h',
  ]);
});

const MARK = (over: Partial<SettingsMark> = {}): SettingsMark => ({ by_kind: 'agent', by_id: 'agt_1', by_name: 'Assistant', version: 9, at: NOW - 60, confirmed: null, ...over });

test('profile marks: an agent value is Told the Assistant until checked; Undo and confirm know its keys', () => {
  const printer = { printer_id: 'prn_1', connection: { kind: 'usb', port: 'COM3' } } as PrinterRecord;
  const none = { value: null, source: null };
  const profile = {
    printer_id: 'prn_1',
    catalog_profile: null,
    values: {
      build_volume_mm: { value: { x: 220, y: 220, z: 250 }, source: 'person' },
      nozzle_diameter_mm: { value: 0.6, source: 'person' },
      nozzle_material: { value: 'hardened_steel', source: 'person' },
      extruder: none,
      leveling: { value: 'mesh', source: 'person' },
      mesh_saved: none,
      heated_bed: none,
      probe_offset_mm: none,
      max_nozzle_c: none,
      max_bed_c: none,
      max_speed_mm_s: none,
      max_accel_mm_s2: none,
      firmware: none,
    },
    temperature_caps: { nozzle_c: null, bed_c: null },
  } as PrinterProfile;
  const marks = {
    'machine.build_volume_mm': MARK({ by_kind: 'person', by_name: 'Phone', confirmed: { by: 'phone:pho_1', at: NOW } }),
    'machine.nozzle_diameter_mm': MARK(),
    'machine.nozzle_material': MARK(),
    'machine.leveling': MARK({ by_name: 'Claude Desktop', confirmed: { by: 'phone:pho_1', at: NOW } }),
  };
  const facts = readPrinterProfile(printer, profile, marks);
  const by = (id: string) => facts.find(f => f.id === id);
  assert.equal(factSourceWords(by('bed')!), 'Set by you');
  assert.equal(by('bed')!.keys, undefined);
  assert.equal(by('nozzle')!.value, '0.6 mm hardened steel');
  assert.equal(factSourceWords(by('nozzle')!), 'Told the Assistant');
  assert.deepEqual(by('nozzle')!.keys, ['machine.nozzle_diameter_mm', 'machine.nozzle_material']);
  assert.equal(factSourceWords(by('leveling')!), 'Checked by you');
  assert.deepEqual(unconfirmedAgentKeys(marks, ['machine.nozzle_diameter_mm', 'machine.leveling', 'machine.extruder']), ['machine.nozzle_diameter_mm']);
  assert.deepEqual(agentMark(marks, 'machine.nozzle_material'), { kind: 'told', name: 'Assistant', version: 9, at: NOW - 60 });
  // An agent's value and a person's on one row take a row each.
  const split = readPrinterProfile(printer, profile, { 'machine.nozzle_diameter_mm': MARK({ by_name: 'Claude Desktop' }) });
  assert.equal(factSourceWords(split.find(f => f.id === 'nozzle-size')!), 'Told Claude Desktop');
  assert.equal(factSourceWords(split.find(f => f.id === 'nozzle-material')!), 'Set by you');
});

test('proposal words: the reason as the agent words, auto-approve, values at a key', () => {
  const p = { by: { kind: 'agent', id: 'agt_1', name: 'Assistant' }, reason: 'You said the bed is now PEI.' } as Proposal;
  assert.equal(proposalReasonWords(p), 'The Assistant: “You said the bed is now PEI.”');
  assert.equal(proposalReasonWords({ ...p, reason: ' ' }), undefined);
  assert.equal(turnsOnAutoApprove([{ key: 'approval_mode', proposed: 'auto_approve' }]), true);
  assert.equal(turnsOnAutoApprove([{ key: 'approval_mode', proposed: 'always_ask' }]), false);
  assert.equal(resolvedAt({ safety: { max_nozzle_c: 250 } }, 'safety.max_nozzle_c'), 250);
  assert.equal(resolvedAt({ approval_mode: 'always_ask' }, 'approval_mode'), 'always_ask');
  assert.equal(resolvedAt({}, 'machine.nozzle_material'), null);
});
