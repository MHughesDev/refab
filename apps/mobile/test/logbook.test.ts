// The printer's logbook and the Assistant's set-up changes on the phone
// (app-ui.md, "Printers and the printer page", parts 5 and 6;
// printer-logbook.md; ADR-0037): `Log a change`, the `Did you…?` answers,
// Undo, `Is this right?`, the source marks and a suggested change. Every tap
// is the person's own request to the PC's API; nothing goes to the
// Assistant.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mountApp } from '../testkit/app.ts';
import { NOW_S } from '../testkit/fake-pc.ts';
import { fire, flush, press, textOf } from '../testkit/render.ts';
import { error, FramePc, withLogbook } from './frame-pc.ts';
import { openPrinter } from './nav.ts';

const actions = (pc: FramePc): string[] => pc.actions.map(r => `${r.method} ${r.path}${r.body ? ` ${r.body}` : ''}`);

test('log_a_change_writes_one_entry_as_the_person', async () => {
  const pc = withLogbook(new FramePc());
  const { view } = await mountApp({ paired: true, pc });
  await openPrinter(view, 'prn_ender3');
  await press(view.find('printer:prn_ender3:log:add'));
  assert.ok(view.find('log-change'), 'the sheet is open');
  // Nothing is saved until a kind is picked and Save is tapped.
  assert.equal(view.find('log-change:save')?.props.disabled, true);
  await press(view.find('log-change:kind:levelled'));
  await fire(view.find('log-change:text'), 'onChangeText', '  Paper test, all four corners  ');
  await press(view.find('log-change:earlier'));
  await press(view.find('log-change:when:1d'));
  assert.deepEqual(actions(pc), []);
  await press(view.find('log-change:save'));
  // One request: the person's own entry, a day ago, the line trimmed.
  assert.deepEqual(actions(pc), [`POST /v1/printers/prn_ender3/log ${JSON.stringify({ kind: 'levelled', text: 'Paper test, all four corners', at: NOW_S - 86400 })}`]);
  assert.equal(view.find('log-change'), undefined, 'the sheet closes');
  await flush();
  // The new entry shows on the page, marked as the person's.
  const row = view.byTestId(/^printer:prn_ender3:log:pev_01NEW\d+$/)[0];
  assert.ok(row, 'the new entry is listed');
  assert.match(textOf(row), /Levelled · Paper test, all four corners/);
  assert.match(textOf(view.find(`${String(row.props.testID)}:meta`)), /· You$/);
  assert.equal(pc.framesFromApp.length, 0, 'nothing to the Assistant');
  await view.unmount();
});

test('did_you_yes_no_answers_the_detected_entry', async () => {
  const pc = withLogbook(new FramePc());
  const { view } = await mountApp({ paired: true, pc });
  await openPrinter(view, 'prn_ender3');
  const id = 'printer:prn_ender3:log:pev_01ENDERMESH';
  // The detected entry, marked Detected, asks its question; the reminder shows first.
  assert.match(textOf(view.find(`${id}:meta`)), /Detected/);
  assert.equal(textOf(view.find(`${id}:question`)).startsWith('Did you relevel?'), true);
  assert.equal(textOf(view.find('printer:prn_ender3:log:due:0')), 'Relevel due · 52 prints');
  // The tap answers once, to the API only.
  await press(view.find(`${id}:yes`));
  assert.deepEqual(actions(pc), [`POST /v1/printers/prn_ender3/log/pev_01ENDERMESH/answer ${JSON.stringify({ answer: 'yes' })}`]);
  await flush();
  // Answered: the question is gone, the entry is Levelled, the reminder cleared.
  assert.equal(view.find(`${id}:question`), undefined);
  assert.match(textOf(view.find(id)), /^Levelled/);
  assert.equal(view.find('printer:prn_ender3:log:due:0'), undefined);

  // `No` on another open question answers it `no` and keeps its kind.
  pc.logs.prn_ender3.entries[1].question = { text: 'Did you change the nozzle?', yes_kind: 'nozzle_changed' };
  pc.logs.prn_ender3.entries[1].answer = null;
  pc.logs.prn_ender3.entries[1].kind = 'calibrated';
  await openPrinter(view, 'prn_mk4');
  await openPrinter(view, 'prn_ender3');
  await press(view.find(`${id}:no`));
  assert.equal(pc.actions.at(-1)?.body, JSON.stringify({ answer: 'no' }));
  await flush();
  assert.equal(view.find(`${id}:question`), undefined);
  assert.match(textOf(view.find(id)), /^Calibrated/);
  assert.equal(pc.framesFromApp.length, 0, 'nothing to the Assistant');
  await view.unmount();
});

test('undo_reverts_the_assistant_change', async () => {
  const pc = withLogbook(new FramePc());
  const { view } = await mountApp({ paired: true, pc });
  await openPrinter(view, 'prn_ender3');
  // The nozzle the person told the Assistant about: its mark, and the change under the entry with Undo.
  assert.equal(textOf(view.find('printer:prn_ender3:profile:nozzle-size:mark')), 'Told the Assistant');
  const entry = 'printer:prn_ender3:log:pev_01ENDERNOZZLE';
  assert.match(textOf(view.find(`${entry}:meta`)), /You, told the Assistant/);
  assert.match(textOf(view.find(`${entry}:change:12`)), /^Nozzle 0\.4 → 0\.6 mm/);
  assert.ok(view.find('printer:prn_ender3:profile:nozzle-size:undo:12'), 'Undo under the value too');
  await press(view.find(`${entry}:undo:12`));
  // One Undo, of that version, by the person.
  assert.deepEqual(actions(pc), ['POST /v1/settings/printer/prn_ender3/versions/12/undo {}']);
  await flush();
  assert.equal(textOf(view.find(`${entry}:said`)), 'Undone.');
  // The value is back to 0.4 and the person's (one row with its material again); the change shows Undone with no Undo.
  assert.match(textOf(view.find('printer:prn_ender3:profile:nozzle')), /0\.4 mm/);
  assert.equal(textOf(view.find('printer:prn_ender3:profile:nozzle:mark')), 'Set by you');
  assert.equal(view.find('printer:prn_ender3:profile:nozzle:undo:12'), undefined);
  assert.equal(textOf(view.find(`${entry}:change:12`)), 'Nozzle 0.4 → 0.6 mm · Undone');
  assert.equal(view.find(`${entry}:undo:12`), undefined);
  assert.equal(pc.framesFromApp.length, 0, 'nothing to the Assistant');
  await view.unmount();

  // A refusal because the value changed since says so in one line, and changes nothing.
  const again = withLogbook(new FramePc());
  again.undoError = error(409, 'changed_since', 'machine.nozzle_diameter_mm changed since');
  const b = await mountApp({ paired: true, pc: again });
  await openPrinter(b.view, 'prn_ender3');
  await press(b.view.find('printer:prn_ender3:profile:nozzle-size:undo:12'));
  await flush();
  assert.equal(textOf(b.view.find('printer:prn_ender3:profile:nozzle-size:said')), 'That value changed since, so it was not undone.');
  assert.ok(b.view.find('printer:prn_ender3:profile:nozzle-size:undo:12'), 'Undo stays');
  await b.view.unmount();
});

test('logbook: Is this right? confirms the agent-set nozzle under auto-approve', async () => {
  const pc = withLogbook(new FramePc());
  const { view } = await mountApp({ paired: true, pc });
  await openPrinter(view, 'prn_mk4');
  assert.equal(textOf(view.find('printer:prn_mk4:profile:nozzle:mark')), 'Told the Assistant');
  assert.match(textOf(view.find('printer:prn_mk4:profile:check')), /Is this right\?/);
  await press(view.find('printer:prn_mk4:profile:confirm'));
  assert.deepEqual(actions(pc), [`POST /v1/settings/printer/prn_mk4/confirm ${JSON.stringify({ keys: ['machine.nozzle_diameter_mm'], version: 3 })}`]);
  await flush();
  assert.equal(view.find('printer:prn_mk4:profile:confirm'), undefined, 'asked once');
  assert.equal(textOf(view.find('printer:prn_mk4:profile:nozzle:mark')), 'Checked by you');
  // Not asked on a printer that is not under auto-approve.
  await openPrinter(view, 'prn_ender3');
  assert.equal(view.find('printer:prn_ender3:profile:check'), undefined);
  assert.equal(pc.framesFromApp.length, 0, 'nothing to the Assistant');
  await view.unmount();
});

test('logbook: a suggested change opens its proposal card, saved only by the tap', async () => {
  const pc = withLogbook(new FramePc());
  const { view } = await mountApp({ paired: true, pc });
  await openPrinter(view, 'prn_mk4');
  const row = view.find('printer:prn_mk4:proposal:spr_01MK4NOZZLE');
  assert.match(textOf(row), /Suggested change.*Suggested by the Assistant/);
  await press(row);
  await flush();
  assert.ok(view.find('screen:proposal'));
  assert.deepEqual(actions(pc), [], 'showing it saves nothing');
  const save = view.byTestId(/:save$/).find(i => typeof i.props.onPress === 'function');
  assert.ok(save);
  await press(save);
  await flush();
  // One change by the person, on the proposal's version, with its ID.
  assert.equal(actions(pc).length, 1);
  const [request] = pc.actions;
  assert.equal(`${request.method} ${request.path}`, 'PATCH /v1/settings/printer/prn_mk4');
  assert.deepEqual(JSON.parse(request.body ?? '{}'), {
    base_version: 3,
    proposal_id: 'spr_01MK4NOZZLE',
    set: { 'machine.nozzle_diameter_mm': 0.8, 'safety.max_nozzle_c': 280 },
  });
  assert.equal(pc.proposalList[0].state, 'saved');
  assert.equal(pc.framesFromApp.length, 0, 'nothing to the Assistant');
  await view.unmount();
});

test('logbook: See all filters by source and kind; a long press edits or deletes', async () => {
  const pc = withLogbook(new FramePc());
  const { view } = await mountApp({ paired: true, pc });
  await openPrinter(view, 'prn_ender3');
  await press(view.find('printer:prn_ender3:log:see-all'));
  assert.ok(view.find('screen:logbook'));
  assert.equal(view.byTestId(/^logbook:prn_ender3:pev_[^:]+$/).length, 3);
  await press(view.find('logbook:prn_ender3:filter:source:detected'));
  await flush();
  assert.deepEqual(
    view.byTestId(/^logbook:prn_ender3:pev_[^:]+$/).map(i => i.props.testID),
    ['logbook:prn_ender3:pev_01ENDERMESH'],
  );
  assert.match(pc.requests.at(-1)?.path ?? '', /source=detected/);
  await press(view.find('logbook:prn_ender3:filter:source:all'));
  await press(view.find('logbook:prn_ender3:filter:kind:cleaned'));
  await flush();
  assert.deepEqual(view.byTestId(/^logbook:prn_ender3:pev_[^:]+$/).map(i => i.props.testID), ['logbook:prn_ender3:pev_01ENDERCLEAN']);

  // Edit: a new line, one PATCH.
  await fire(view.find('logbook:prn_ender3:pev_01ENDERCLEAN'), 'onLongPress', undefined);
  assert.ok(view.find('log-entry'));
  await fire(view.find('log-entry:text'), 'onChangeText', 'Wiped the bed with IPA');
  await press(view.find('log-entry:save'));
  assert.deepEqual(actions(pc), [`PATCH /v1/printers/prn_ender3/log/pev_01ENDERCLEAN ${JSON.stringify({ text: 'Wiped the bed with IPA' })}`]);
  await flush();
  assert.match(textOf(view.find('logbook:prn_ender3:pev_01ENDERCLEAN')), /Wiped the bed with IPA/);

  // Delete of an entry with a change not undone asks first, and never undoes it.
  await press(view.find('logbook:prn_ender3:filter:kind:all'));
  await flush();
  await fire(view.find('logbook:prn_ender3:pev_01ENDERNOZZLE'), 'onLongPress', undefined);
  await press(view.find('log-entry:delete'));
  assert.ok(view.find('log-entry:asks'));
  assert.equal(pc.actions.length, 1, 'asked first');
  await press(view.find('log-entry:delete'));
  assert.deepEqual(actions(pc).slice(1), ['DELETE /v1/printers/prn_ender3/log/pev_01ENDERNOZZLE']);
  await flush();
  assert.equal(view.find('logbook:prn_ender3:pev_01ENDERNOZZLE'), undefined);
  assert.equal(pc.settingsDocs.prn_ender3.marks?.['machine.nozzle_diameter_mm']?.by_kind, 'agent', 'the change stays');
  assert.equal(pc.framesFromApp.length, 0, 'nothing to the Assistant');
  await view.unmount();
});
