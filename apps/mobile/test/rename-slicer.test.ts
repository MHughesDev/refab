// G-01 on the phone: Rename on the printer page (app-ui.md, "The printer
// page"; printers-api.md, "Renaming a printer") and the read-only slicer
// line in Settings (app-ui.md, "The menu"; jobs-api.md, "Slicer"). Rename
// is the person's own tap: typing sends nothing, `Save` sends one
// `PATCH /v1/printers/{printer_id}`, a refusal keeps the sheet with the
// server's words. The phone only reads the slicer; it never searches for
// or chooses one.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { nameSavable } from '../src/ui/PrinterPage.ts';
import { mountApp } from '../testkit/app.ts';
import { fire, isDisabled, press, textOf } from '../testkit/render.ts';
import { error, FramePc } from './frame-pc.ts';
import { openPrinter, openSettings } from './nav.ts';

const ID = 'prn_ender3';

function writes(pc: FramePc): { method: string; path: string; body?: string }[] {
  return pc.requests.filter(r => r.method !== 'GET').map(r => ({ method: r.method, path: r.path, body: r.body }));
}

test('rename: a tap on the name opens Rename; Save sends one PATCH and the new name shows', async () => {
  const pc = new FramePc();
  const before = pc.printers.find(p => p.printer_id === ID)!.name;
  const { view } = await mountApp({ paired: true, pc });
  await openPrinter(view, ID);
  const sent = writes(pc).length;

  await press(view.find(`printer:${ID}:rename`));
  const field = view.find(`printer:${ID}:rename:name`);
  assert.ok(field, 'the Rename sheet is open');
  assert.equal(field.props.value, before, 'the field starts with the name');
  // Typing sends nothing; an empty name or one over 64 characters is not sendable.
  await fire(field, 'onChangeText', '   ');
  assert.equal(isDisabled(view.find(`printer:${ID}:rename:save`)), true);
  await fire(view.find(`printer:${ID}:rename:name`), 'onChangeText', '  Workshop Ender  ');
  assert.equal(isDisabled(view.find(`printer:${ID}:rename:save`)), false);
  assert.equal(writes(pc).length, sent, 'typing sends nothing');

  await press(view.find(`printer:${ID}:rename:save`));
  assert.deepEqual(writes(pc).slice(sent), [{ method: 'PATCH', path: `/v1/printers/${ID}`, body: '{"name":"Workshop Ender"}' }]);
  assert.equal(view.find(`printer:${ID}:rename:name`), undefined, 'the sheet closes');
  assert.match(view.text(), /Workshop Ender/, 'the page shows the new name');
  await view.unmount();
});

test('rename: a refusal shows the server words and keeps the sheet; Cancel sends nothing', async () => {
  const pc = new FramePc();
  pc.renameError = error(400, 'bad_request', 'name must be 1 to 64 characters');
  const { view } = await mountApp({ paired: true, pc });
  await openPrinter(view, ID);
  const sent = writes(pc).length;
  await press(view.find(`printer:${ID}:rename`));
  await fire(view.find(`printer:${ID}:rename:name`), 'onChangeText', 'Left');
  await press(view.find(`printer:${ID}:rename:save`));
  assert.match(textOf(view.find(`printer:${ID}:rename:error`)), /1 to 64 characters/);
  assert.ok(view.find(`printer:${ID}:rename:name`), 'the sheet stays');
  assert.equal(writes(pc).length, sent + 1);

  await press(view.find(`printer:${ID}:rename:cancel`));
  assert.equal(view.find(`printer:${ID}:rename:name`), undefined);
  assert.equal(writes(pc).length, sent + 1, 'Cancel sends nothing');
  await view.unmount();

  assert.equal(nameSavable(''), false);
  assert.equal(nameSavable(' a '), true);
  assert.equal(nameSavable('x'.repeat(64)), true);
  assert.equal(nameSavable('x'.repeat(65)), false);
});

test('settings: the slicer is one read-only line from GET /v1/slicer', async () => {
  const pc = new FramePc();
  const { view } = await mountApp({ paired: true, pc });
  await openSettings(view);
  assert.equal(textOf(view.find('settings:slicer:line')), 'OrcaSlicer 2.1.1 on the PC');
  assert.equal(view.find('settings:slicer:hint'), undefined);
  assert.ok(pc.requests.some(r => r.method === 'GET' && r.path === '/v1/slicer'));
  // Read-only: nothing on the line can be pressed, and the phone never searches or chooses.
  assert.deepEqual(view.byTestId(/^settings:slicer/).filter(i => typeof i.props.onPress === 'function'), []);
  assert.equal(pc.requests.some(r => r.path.startsWith('/v1/slicer') && r.method !== 'GET'), false);
  await view.unmount();

  const none = new FramePc();
  none.slicer = { found: null, how: null, chosen: null, override: false };
  const app = await mountApp({ paired: true, pc: none });
  await openSettings(app.view);
  assert.equal(textOf(app.view.find('settings:slicer:line')), 'No slicer found on the PC');
  assert.equal(textOf(app.view.find('settings:slicer:hint')), 'Install OrcaSlicer on the PC; Refab finds it by itself.');
  await app.view.unmount();
});
