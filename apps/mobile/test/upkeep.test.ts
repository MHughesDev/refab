// W-11 (ADR-0060 item 9; app-ui.md, "Settings"): the phone's Settings holds
// exactly the kept groups, in order. Updates and back-ups happen by
// themselves on the PC and have no group here. W-10 adds `Agent access`
// first.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mountApp } from '../testkit/app.ts';
import { textOf } from '../testkit/render.ts';
import { ON_THE_PC_LINE, SETTINGS_GROUPS } from '../src/ui/Settings.ts';
import { openSettings } from './nav.ts';

test('settings_lists_only_the_kept_sections', async () => {
  const { view } = await mountApp({ paired: true });
  await openSettings(view);
  const groups = view.byTestId(/^settings:group:[a-z-]+$/).map(n => String(n.props.testID).slice('settings:group:'.length));
  const kept = groups[0] === 'agent-access' ? groups.slice(1) : groups;
  assert.deepEqual(kept, ['assistant', 'printers', 'phones', 'slicer', 'scanning', 'about']);
  assert.deepEqual(
    SETTINGS_GROUPS.map(g => g.label),
    ['Assistant', 'Printers', 'Phones', 'Slicer', 'Scanning', 'About'],
  );
  // Each group under its label.
  for (const g of SETTINGS_GROUPS) assert.match(textOf(view.find(`settings:group:${g.id}`)), new RegExp(`^${g.label}`), g.id);
  assert.equal(textOf(view.find('settings:assistant')).includes('Key and model'), true);
  // What only the PC does, in one line above About.
  assert.equal(textOf(view.find('settings:on-the-pc')), ON_THE_PC_LINE);
  for (const gone of [/Updates\b(?!, back-ups)/, /Back up now/, /Check for updates/, /Start with Windows/, /Theme/]) {
    assert.doesNotMatch(view.text().replace(ON_THE_PC_LINE, ''), gone);
  }
  await view.unmount();
});
