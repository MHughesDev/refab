// The printer profile form (app-ui.md, "The profile form", "This printer",
// Add printer step 2; printers-api.md, "Printer profile"; ADR-0033): one
// form, the SettingsCard's `machine_profile` section, prefilled from the
// person, then the printer, then the matching catalog profile, each value
// marked with its source, and saved by the person's tap as one settings
// change. The Assistant places it by printer ID only; nothing in it reaches
// the Assistant.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { ReactTestInstance } from 'react-test-renderer';
import { BASIC_CATALOG_ID, REFAB_CATALOG_ID } from '#a2ui';
import { mountApp } from '../testkit/app.ts';
import type { Mounted } from '../testkit/render.ts';
import { fire, flush, press, textOf } from '../testkit/render.ts';
import { PROFILE_CHANGED_WORDS } from '@refab/client/status/profile';
import { ENDER3_CHANGE, error, FramePc, profileOf, reportedEnder3, setUpEnder3 } from './frame-pc.ts';
import { openPrinter, openPrinters, openSettings } from './nav.ts';

const REFAB = { '@catalogId': REFAB_CATALOG_ID };

type Find = (suffix: string) => ReactTestInstance | undefined;

/** The profile form card for a printer as the app placed it (`card:SettingsCard:…`), or the one in a chat surface. */
function form(view: Mounted, container: string): Find {
  const card = view.find(container);
  assert.ok(card, `${container} is shown`);
  return suffix => card.findAll(i => typeof i.type === 'string' && typeof i.props.testID === 'string' && /^a2ui:[^:]+:/.test(i.props.testID) && i.props.testID.replace(/^a2ui:[^:]+:/, '') === suffix)[0];
}

const LOCAL = (printerId: string): string => `card:SettingsCard:local:settings:${printerId}:machine_profile`;

/** What the form shows: each field's value and its mark. */
function snapshot(f: Find): Record<string, string> {
  const checked = (prefix: string, values: string[]): string => values.find(v => f(`${prefix}:${v}`)?.props.accessibilityState?.checked) ?? '';
  return {
    model: checked('model', ['creality_ender_3', 'none']),
    bed: ['bed-x', 'bed-y', 'bed-z'].map(k => f(k)?.props.value).join(' × '),
    'bed mark': textOf(f('mark:bed')),
    nozzle: String(f('nozzle-size')?.props.value),
    'nozzle mark': textOf(f('mark:nozzle-size')),
    material: String(f('nozzle-material')?.props.value),
    'material mark': textOf(f('mark:nozzle-material')),
    leveling: checked('leveling', ['none', 'manual', 'abl', 'mesh']),
    'leveling mark': textOf(f('mark:leveling')),
    extruder: checked('extruder', ['direct', 'bowden']),
    'extruder mark': textOf(f('mark:extruder')),
    'max nozzle': String(f('max-nozzle')?.props.value),
    'max nozzle mark': textOf(f('mark:max-nozzle')),
    'max bed': String(f('max-bed')?.props.value),
    'max bed mark': textOf(f('mark:max-bed')),
  };
}

/** A just-added stock Ender 3, as Add printer's step 2 and the form show it. */
const NEW_ENDER3 = {
  model: 'creality_ender_3',
  bed: '220 × 220 × 250',
  'bed mark': 'Usual for this model',
  nozzle: '0.4',
  'nozzle mark': 'Usual for this model',
  material: '',
  'material mark': 'Not known',
  leveling: 'none',
  'leveling mark': 'From printer',
  extruder: '',
  'extruder mark': 'Not known',
  'max nozzle': '260',
  'max nozzle mark': 'Usual for this model',
  'max bed': '110',
  'max bed mark': 'Usual for this model',
};

/** Menu → Printers → Add printer → tap COM3: step 2 for `prn_new`. */
async function addEnder3(pc: FramePc): Promise<Mounted> {
  const { view } = await mountApp({ paired: true, pc });
  await openPrinters(view);
  await press(view.find('printers:add'));
  await press(view.find('add-printer:port:usb:COM3'));
  assert.match(textOf(view.find('add-printer:screen')), /Is this right\?/);
  return view;
}

test('profile_form_prefills_detected_then_catalog', async () => {
  // A new Ender 3 reported its levelling and firmware: those come from the printer,
  // the rest from the catalog profile its name matches.
  const pc = new FramePc();
  const view = await addEnder3(pc);
  await press(view.find('add-printer:change'));
  assert.deepEqual(snapshot(form(view, LOCAL('prn_new'))), NEW_ENDER3);
  await view.unmount();

  // The printer's word beats the catalog's: a reported bed size and a probe.
  const probe = new FramePc();
  probe.newProfile = id =>
    profileOf(id, {
      build_volume_mm: { value: { x: 235, y: 235, z: 250 }, source: 'detected' },
      leveling: { value: 'abl', source: 'detected' },
      firmware: { value: 'Marlin 2.1.2', source: 'detected' },
    });
  const b = await addEnder3(probe);
  await press(b.find('add-printer:change'));
  const shown = snapshot(form(b, LOCAL('prn_new')));
  assert.equal(shown.bed, '235 × 235 × 250');
  assert.equal(shown['bed mark'], 'From printer');
  assert.equal(shown.leveling, 'abl');
  assert.equal(shown.nozzle, '0.4');
  assert.equal(shown['nozzle mark'], 'Usual for this model');
  await b.unmount();

  // The person's word beats the printer's, and a catalog profile picked before is kept.
  const set = new FramePc();
  const c = (await mountApp({ paired: true, pc: set })).view;
  await openSettings(c);
  const done = snapshot(form(c, LOCAL('prn_ender3')));
  assert.equal(done.model, 'creality_ender_3');
  assert.equal(done.leveling, 'manual');
  assert.equal(done['leveling mark'], 'Set by you');
  assert.equal(done.material, 'brass');
  // A printer whose name and firmware name no catalog model: nothing from the catalog.
  const mk4 = snapshot(form(c, LOCAL('prn_mk4')));
  assert.equal(mk4.model, 'none');
  assert.equal(mk4.nozzle, '');
  assert.equal(mk4['nozzle mark'], 'Not known');
  await c.unmount();
});

test('profile_form_marks_each_source', async () => {
  // On the printer page, This printer reads the profile: every value with its mark.
  const pc = new FramePc();
  pc.profiles.prn_ender3 = profileOf(
    'prn_ender3',
    {
      build_volume_mm: { value: { x: 220, y: 220, z: 250 }, source: 'person' },
      nozzle_diameter_mm: { value: 0.4, source: 'catalog' },
      nozzle_material: { value: 'brass', source: 'person' },
      leveling: { value: 'none', source: 'detected' },
      extruder: { value: 'bowden', source: 'catalog' },
      max_nozzle_c: { value: 260, source: 'person' },
      max_bed_c: { value: 110, source: 'person' },
      firmware: { value: 'Marlin 2.0.9.3', source: 'detected' },
    },
    { catalog_profile: { id: 'creality_ender_3', name: 'Creality Ender 3 (stock firmware)' }, temperature_caps: { nozzle_c: 240, bed_c: 110 } },
  );
  const { view } = await mountApp({ paired: true, pc });
  await openPrinter(view, 'prn_ender3');
  const row = (id: string): string => textOf(view.find(`printer:prn_ender3:profile:${id}`));
  assert.match(row('bed'), /Bed size.*220 × 220 × 250 mm.*Set by you/);
  // Size and material from different sources: a row each.
  assert.match(row('nozzle-size'), /Nozzle.*0\.4 mm.*Usual for this model/);
  assert.match(row('nozzle-material'), /Material.*brass.*Set by you/);
  assert.match(row('leveling'), /Bed levelling.*None.*From printer/);
  assert.match(row('extruder'), /Extruder.*Bowden.*Usual for this model/);
  // The caps in force: the person's lower nozzle limit, both the person's.
  assert.match(row('hottest'), /Hottest allowed.*Nozzle 240° · Bed 110°.*Set by you/);
  assert.match(row('firmware'), /Firmware.*Marlin 2\.0\.9\.3.*From printer/);
  assert.match(row('connection'), /Connection.*USB · COM3/);
  assert.equal(view.find('printer:prn_ender3:profile:connection:mark'), undefined, 'the connection has no source');
  // Every mark is one of the plain words, after a dot.
  const marks = view.byTestId(/^printer:prn_ender3:profile:.+:mark$/).map(m => textOf(m));
  assert.equal(marks.length, 7);
  for (const m of marks) assert.ok(['From printer', 'Usual for this model', 'Set by you'].includes(m), m);

  // Change opens the form; each field carries its mark, and a field the person changes is theirs.
  await press(view.find('printer:prn_ender3:profile:change'));
  assert.ok(view.find('screen:printer-profile:screen'));
  const f = form(view, LOCAL('prn_ender3'));
  const shown = snapshot(f);
  assert.equal(shown['nozzle mark'], 'Usual for this model');
  assert.equal(shown['leveling mark'], 'From printer');
  assert.equal(shown['material mark'], 'Set by you');
  assert.equal(shown['extruder mark'], 'Usual for this model');
  await fire(f('nozzle-size'), 'onChangeText', '0.6');
  assert.equal(textOf(form(view, LOCAL('prn_ender3'))('mark:nozzle-size')), 'Set by you');
  await press(form(view, LOCAL('prn_ender3'))('leveling:manual'));
  assert.equal(textOf(form(view, LOCAL('prn_ender3'))('mark:leveling')), 'Set by you');
  await view.unmount();

  // A cap the printer reported is From printer; an unknown one is Not set.
  const caps = new FramePc();
  caps.profiles.prn_ender3 = profileOf(
    'prn_ender3',
    { max_nozzle_c: { value: 275, source: 'detected' } },
    { temperature_caps: { nozzle_c: 275, bed_c: null } },
  );
  const b = (await mountApp({ paired: true, pc: caps })).view;
  await openPrinter(b, 'prn_ender3');
  assert.match(textOf(b.find('printer:prn_ender3:profile:hottest')), /Nozzle 275° · Bed not set.*From printer/);
  await b.unmount();
});

test('profile_form_saves_as_one_person_change: placed by the Assistant, saved by the tap, one PATCH, nothing to the Assistant', async () => {
  const pc = new FramePc();
  const { view } = await mountApp({ paired: true, pc });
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
  const f = form(view, 'chat:surface:srf_profile');
  assert.match(textOf(view.find('chat:surface:srf_profile')), /Printer profile · Ender 3/);
  // Placing it changed nothing: it only read the profile and the printer.
  assert.equal(pc.actions.length, 0);
  const framesBefore = pc.framesFromApp.length;

  await fire(f('nozzle-size'), 'onChangeText', '0.6');
  await press(f('extruder:bowden'));
  await fire(f('max-bed'), 'onChangeText', '100');
  await press(form(view, 'chat:surface:srf_profile')('save'));

  assert.deepEqual(pc.actions.map(r => `${r.method} ${r.path}`), ['PATCH /v1/settings/printer/prn_ender3']);
  assert.deepEqual(JSON.parse(pc.actions[0].body ?? '{}'), {
    set: { 'machine.nozzle_diameter_mm': 0.6, 'machine.extruder': 'bowden', 'machine.max_bed_c': 100 },
    base_version: 4,
  });
  // The phone's own credential: the person, not an agent grant.
  assert.match(pc.actions[0].headers.Authorization, /^Bearer rfp\./);
  assert.equal(pc.framesFromApp.length, framesBefore, 'nothing went to the Assistant');
  assert.match(textOf(view.find('chat:surface:srf_profile')), /Saved\./);

  // Clearing a value that was the person's unsets it; a value from the printer is never copied.
  pc.profiles.prn_ender3 = setUpEnder3('prn_ender3');
  await fire(form(view, 'chat:surface:srf_profile')('nozzle-material'), 'onChangeText', '');
  await press(form(view, 'chat:surface:srf_profile')('save'));
  assert.deepEqual(JSON.parse(pc.actions[1].body ?? '{}'), { unset: ['machine.nozzle_material'], base_version: 4 });
  await view.unmount();
});

test('profile_form_saves_as_one_person_change: a card without a printer ID is not placed', async () => {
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
  assert.equal(view.byTestId(/:model:/).length, 0);
  assert.equal(pc.actions.length, 0);
  await view.unmount();
});

test('profile_form_in_printer_settings_matches_add_flow', async () => {
  // Add printer's step 2: what Looks right would save, and the form Change something opens.
  const pc = new FramePc();
  const view = await addEnder3(pc);
  await press(view.find('add-printer:change'));
  const inAdd = snapshot(form(view, LOCAL('prn_new')));
  assert.deepEqual(inAdd, NEW_ENDER3);
  // Saving the form unchanged sends exactly what Looks right sends (without a new name).
  await press(form(view, LOCAL('prn_new'))('save'));
  const fromForm = JSON.parse(pc.actions.at(-1)?.body ?? '{}');
  assert.deepEqual(fromForm, ENDER3_CHANGE);
  await press(view.find('add-printer:done'));
  assert.ok(view.find('printer:prn_new'));

  // The printer's settings (menu → Settings) and its page's Change show the same form, the same values.
  // (The fake PC still answers what the printer reported; the form is the same card on the same data.)
  await openSettings(view);
  assert.deepEqual(snapshot(form(view, LOCAL('prn_new'))), inAdd);
  await openPrinter(view, 'prn_new');
  await press(view.find('printer:prn_new:profile:change'));
  assert.deepEqual(snapshot(form(view, LOCAL('prn_new'))), inAdd);
  await view.unmount();

  // And Looks right, for the same printer, sends the same change.
  const again = new FramePc();
  const b = await addEnder3(again);
  await press(b.find('add-printer:looks-right'));
  assert.deepEqual(JSON.parse(again.actions.at(-1)?.body ?? '{}'), fromForm);
  await b.unmount();
});

/** The just-added Ender 3 after the other app (or the printer) moved its layer to version 9: now it reports a probe. */
function movedOn(printerId: string): ReturnType<typeof reportedEnder3> {
  const was = reportedEnder3(printerId);
  return { ...was, version: 9, values: { ...was.values, leveling: { value: 'abl', source: 'detected' } } };
}

test('profile_change_conflict_shows_values_now (G-04): Looks right sends the version shown; a conflict shows the values now and the next press sends theirs', async () => {
  const pc = new FramePc();
  const view = await addEnder3(pc);
  assert.match(textOf(view.find('add-printer:profile:leveling')), /None/);
  // Meanwhile the window saved (or the printer reported): the layer is at 9.
  pc.newProfile = id => movedOn(id);
  pc.patchError = error(409, 'version_conflict', 'the layer is at version 9, not 4');
  await press(view.find('add-printer:looks-right'));
  assert.equal(JSON.parse(pc.actions.at(-1)?.body ?? '{}').base_version, 4);
  // The values now, in place of what the person saw; nothing moved on.
  assert.equal(textOf(view.find('add-printer:error')), PROFILE_CHANGED_WORDS);
  assert.match(textOf(view.find('add-printer:profile:leveling')), /Probe.*From printer/);
  assert.equal(view.find('printer:prn_new'), undefined);
  // The next press saves against the version it now shows.
  pc.patchError = undefined;
  await press(view.find('add-printer:looks-right'));
  assert.deepEqual(JSON.parse(pc.actions.at(-1)?.body ?? '{}'), { ...ENDER3_CHANGE, base_version: 9 });
  assert.ok(view.find('printer:prn_new'));
  await view.unmount();
});

test('profile_change_conflict_shows_values_now (G-04): the profile form saves with the version shown; a conflict refills it with the values now and the next Save sends theirs', async () => {
  const pc = new FramePc();
  const view = await addEnder3(pc);
  await press(view.find('add-printer:change'));
  const f = (): Find => form(view, LOCAL('prn_new'));
  await fire(f()('max-bed'), 'onChangeText', '100');
  pc.newProfile = id => movedOn(id);
  pc.patchError = error(409, 'version_conflict', 'the layer is at version 9, not 4');
  await press(f()('save'));
  const refused = JSON.parse(pc.actions.at(-1)?.body ?? '{}');
  assert.equal(refused.base_version, 4);
  assert.equal(refused.set['machine.max_bed_c'], 100);
  await flush();
  // The form shows the values now: the printer's probe, and the person's edit gone.
  assert.ok(textOf(view.find(LOCAL('prn_new'))).includes(PROFILE_CHANGED_WORDS));
  assert.equal(f()('leveling:abl')?.props.accessibilityState.checked, true);
  assert.equal(f()('max-bed')?.props.value, '110');
  // The person decides again; the next Save carries the new version.
  pc.patchError = undefined;
  await fire(f()('max-bed'), 'onChangeText', '100');
  await press(f()('save'));
  const saved = JSON.parse(pc.actions.at(-1)?.body ?? '{}');
  assert.equal(saved.base_version, 9);
  assert.equal(saved.set['machine.max_bed_c'], 100);
  assert.match(textOf(view.find(LOCAL('prn_new'))), /Saved\./);
  await view.unmount();
});
