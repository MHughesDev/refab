// G-09: a printer's allowed Klipper macros (`safety.allowed_macros`) are one
// read-only line in the phone's printer settings (app-ui.md, "Per-printer
// settings (M2)"). The phone never edits them: no field, no button, no
// request; only a person's click in the Windows app changes them.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mountApp } from '../testkit/app.ts';
import { FakePc } from '../testkit/fake-pc.ts';
import { flush, textOf } from '../testkit/render.ts';
import { allowedMacrosLine } from '../src/ui/Settings.ts';
import { openSettings } from './nav.ts';

test('allowed_macros_line_words', () => {
  assert.equal(allowedMacrosLine(['CLEAN_NOZZLE', 'purge_line']), 'Allowed macros: CLEAN_NOZZLE, PURGE_LINE. Change them in the Windows app.');
  assert.equal(allowedMacrosLine([]), 'Allowed macros: none. Change them in the Windows app.');
  assert.equal(allowedMacrosLine(undefined), 'Allowed macros: none. Change them in the Windows app.');
  assert.equal(allowedMacrosLine('CLEAN_NOZZLE'), 'Allowed macros: none. Change them in the Windows app.');
});

test('allowed_macros_read_only_on_the_phone', async () => {
  const pc = new FakePc();
  const ids = Object.keys(pc.settingsDocs);
  assert.ok(ids.length >= 2);
  const [withMacros, without] = ids as [string, string];
  const doc = pc.settingsDocs[withMacros]!;
  doc.resolved.safety = { ...doc.resolved.safety, allowed_macros: ['CLEAN_NOZZLE', 'PURGE_LINE'] };
  const { view } = await mountApp({ paired: true, pc });
  await openSettings(view);
  await flush();
  assert.equal(textOf(view.find(`settings:${withMacros}:macros`)), 'Allowed macros: CLEAN_NOZZLE, PURGE_LINE. Change them in the Windows app.');
  assert.equal(textOf(view.find(`settings:${without}:macros`)), 'Allowed macros: none. Change them in the Windows app.');
  // Read-only: the line is text, with nothing to press or type in it.
  const line = view.find(`settings:${withMacros}:macros`)!;
  assert.equal(line.findAll(i => typeof i.props.onPress === 'function' || typeof i.props.onChangeText === 'function').length, 0);
  // Nothing anywhere names the key in a request the phone sent.
  assert.equal(
    pc.actions.filter(r => (r.body ?? '').includes('allowed_macros')).length,
    0,
    'the phone never writes the allowed macros',
  );
  await view.unmount();
});
