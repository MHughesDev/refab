// The SettingsCard's `machine_profile` section (app-ui.md; printers-api.md
// "Machine profiles"): placed by the Assistant by printer ID only, saved by
// the person's tap as one settings change, exactly as Add printer does.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { BASIC_CATALOG_ID, MACHINE_PROFILES, REFAB_CATALOG_ID } from '#a2ui';
import { MACHINE_PROFILES as ADD_PRINTER_PROFILES } from '../src/ui/AddPrinter.ts';
import { mountApp } from '../testkit/app.ts';
import { flush, press, textOf } from '../testkit/render.ts';

const REFAB = { '@catalogId': REFAB_CATALOG_ID };

test('machine_profile_card_saves_profile_as_the_person: one PATCH with the profile, nothing to the Assistant', async () => {
  // Add printer and the card share one table.
  assert.equal(ADD_PRINTER_PROFILES, MACHINE_PROFILES);
  const { view, pc } = await mountApp({ paired: true });
  pc.push({ type: 'assistant.status', available: true });
  pc.push({
    type: 'assistant.a2ui',
    payload: {
      version: '1.0',
      createSurface: {
        surfaceId: 'srf_profile',
        catalogId: BASIC_CATALOG_ID,
        components: [{ id: 'root', component: 'SettingsCard', ...REFAB, printerId: 'prn_ender3', section: 'machine_profile' }],
      },
    },
  });
  await flush();
  const card = view.find('chat:surface:srf_profile');
  assert.match(textOf(card), /Machine profile · Ender 3/);
  const framesBefore = pc.framesFromApp.length;
  await press(view.byTestId(/^a2ui:.*:profile:creality_ender3_stock$/)[0]);
  await press(view.byTestId(/^a2ui:.*:save$/)[0]);

  assert.deepEqual(pc.actions.map(r => `${r.method} ${r.path}`), ['PATCH /v1/settings/printer/prn_ender3']);
  assert.deepEqual(JSON.parse(pc.actions[0].body ?? '{}'), { set: MACHINE_PROFILES[0].settings });
  // The phone's own credential: the person, not an agent grant.
  assert.match(pc.actions[0].headers.Authorization, /^Bearer rfp\./);
  assert.equal(pc.framesFromApp.length, framesBefore);
  await view.unmount();
});

test('machine_profile_card_without_printer_id_not_placed: in the app', async () => {
  const { view, pc } = await mountApp({ paired: true });
  pc.push({ type: 'assistant.status', available: true });
  pc.push({
    type: 'assistant.a2ui',
    payload: {
      version: '1.0',
      createSurface: {
        surfaceId: 'srf_noid',
        catalogId: BASIC_CATALOG_ID,
        components: [{ id: 'root', component: 'SettingsCard', ...REFAB, section: 'machine_profile' }],
      },
    },
  });
  await flush();
  assert.equal(view.find('chat:surface:srf_noid'), undefined);
  assert.equal(view.byTestId(/:profile:/).length, 0);
  assert.equal(pc.actions.length, 0);
  await view.unmount();
});
