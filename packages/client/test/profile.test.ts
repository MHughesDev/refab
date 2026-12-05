// The printer profile in plain words and the profile form's one change
// (app-ui.md, "This printer", "The profile form"; printers-api.md, "Printer
// profile"): pure, shared by the phone and the window.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { PrinterProfile, PrinterRecord, Sourced } from '../src/api/types.ts';
import { MACHINE_PROFILES } from '../src/status/catalog.ts';
import {
  catalogChange,
  catalogHints,
  chooseCatalog,
  editField,
  hasDetected,
  isEmptyChange,
  isVersionConflict,
  matchCatalog,
  prefillProfileForm,
  profileChange,
  readPrinterProfile,
  readProfileForm,
  PROFILE_CHANGED_WORDS,
} from '../src/status/profile.ts';
import type { CatalogProfile } from '../src/status/profile.ts';

const ENDER3: CatalogProfile = {
  id: 'creality_ender_3',
  label: 'Creality Ender 3 (stock firmware)',
  make: 'Creality',
  model: 'Ender 3',
  match: ['Ender 3'],
  values: { build_volume_mm: { x: 220, y: 220, z: 250 }, nozzle_diameter_mm: 0.4, max_nozzle_c: 260, max_bed_c: 110, heated_bed: true },
};
const CATALOG = [ENDER3];

const NONE: Sourced<never> = { value: null, source: null };

function profile(values: Partial<PrinterProfile['values']> = {}, extra: Partial<PrinterProfile> = {}): PrinterProfile {
  return {
    printer_id: 'prn_1',
    version: 3,
    catalog_profile: null,
    values: {
      build_volume_mm: NONE,
      nozzle_diameter_mm: NONE,
      nozzle_material: NONE,
      extruder: NONE,
      leveling: NONE,
      mesh_saved: NONE,
      heated_bed: NONE,
      probe_offset_mm: NONE,
      max_nozzle_c: NONE,
      max_bed_c: NONE,
      max_speed_mm_s: NONE,
      max_accel_mm_s2: NONE,
      firmware: NONE,
      ...values,
    },
    temperature_caps: { nozzle_c: null, bed_c: null },
    ...extra,
  };
}

const PRINTER: PrinterRecord = {
  printer_id: 'prn_1',
  device_id: 'dev_1',
  name: 'Ender 3',
  driver: 'marlin_usb',
  connection: { kind: 'usb', port: 'COM3' },
  discovery_key: null,
  state: null,
  local_settings: null,
  telemetry: null,
};

test('profile_form_prefills_detected_then_catalog: matching and prefilling', () => {
  assert.equal(matchCatalog(CATALOG, ['ENDER-3'])?.id, 'creality_ender_3');
  assert.equal(matchCatalog(CATALOG, ['Workshop ender3 left'])?.id, 'creality_ender_3');
  assert.equal(matchCatalog(CATALOG, ['Prusa MK4', null, undefined, '']), undefined);
  assert.deepEqual(catalogHints('Ender 3', profile({ firmware: { value: 'Marlin', source: 'detected' } })), ['Ender 3', 'Marlin']);

  // The printer's report first, then the matched catalog profile for the rest.
  const reported = profile({
    build_volume_mm: { value: { x: 235, y: 235, z: 250 }, source: 'detected' },
    leveling: { value: 'abl', source: 'detected' },
  });
  const form = prefillProfileForm(reported, CATALOG, ['Ender 3']);
  assert.equal(form.catalogId, 'creality_ender_3');
  assert.deepEqual(form.fields.build_volume_mm, { value: { x: 235, y: 235, z: 250 }, source: 'detected', edited: false });
  assert.deepEqual(form.fields.leveling, { value: 'abl', source: 'detected', edited: false });
  assert.deepEqual(form.fields.nozzle_diameter_mm, { value: 0.4, source: 'catalog', edited: false });
  assert.deepEqual(form.fields.max_nozzle_c, { value: 260, source: 'catalog', edited: false });
  assert.deepEqual(form.fields.extruder, { value: null, source: null, edited: false });

  // The person's value beats the printer's; a pick made before is kept even if the name no longer matches.
  const mine = profile(
    { leveling: { value: 'manual', source: 'person' }, extruder: { value: 'bowden', source: 'catalog' } },
    { catalog_profile: { id: 'creality_ender_3', name: 'Creality Ender 3 (stock firmware)' } },
  );
  const again = prefillProfileForm(mine, CATALOG, ['Left printer']);
  assert.equal(again.catalogId, 'creality_ender_3');
  assert.equal(again.fields.leveling.source, 'person');
  // What the recorded pick said stays, even if this app's catalog no longer has it.
  assert.deepEqual(again.fields.extruder, { value: 'bowden', source: 'catalog', edited: false });

  // No match: nothing from the catalog.
  const bare = prefillProfileForm(profile(), CATALOG, ['Prusa MK4']);
  assert.equal(bare.catalogId, null);
  assert.equal(bare.fields.nozzle_diameter_mm.value, null);

  // Choosing a model refills only what came from the catalog.
  const typed = editField(bare, 'max_bed_c', 90);
  const chosen = chooseCatalog(typed, CATALOG, 'creality_ender_3');
  assert.equal(chosen.fields.nozzle_diameter_mm.value, 0.4);
  assert.deepEqual(chosen.fields.max_bed_c, { value: 90, source: 'person', edited: true });
  const none = chooseCatalog(chosen, CATALOG, null);
  assert.equal(none.catalogId, null);
  assert.equal(none.fields.nozzle_diameter_mm.value, null);
  assert.equal(none.fields.max_bed_c.value, 90);
});

test('profile_form_saves_as_one_person_change: what the change writes', () => {
  const reported = profile({ leveling: { value: 'none', source: 'detected' }, firmware: { value: 'Marlin 2.0.9.3', source: 'detected' } });
  const form = prefillProfileForm(reported, CATALOG, ['Ender 3']);
  // The pick with its values and identity; the catalog's values as the person's; the printer's not copied.
  assert.deepEqual(profileChange(form, reported, CATALOG), {
    set: {
      'machine.catalog_profile': { id: 'creality_ender_3', name: 'Creality Ender 3 (stock firmware)', ...ENDER3.values },
      'identity.make': 'Creality',
      'identity.model': 'Ender 3',
      'machine.build_volume_mm': { x: 220, y: 220, z: 250 },
      'machine.nozzle_diameter_mm': 0.4,
      'machine.max_nozzle_c': 260,
      'machine.max_bed_c': 110,
    },
    base_version: 3,
  });
  // An edit to a value from the printer makes it the person's.
  assert.deepEqual(profileChange(editField(form, 'leveling', 'manual'), reported, CATALOG).set?.['machine.leveling'], 'manual');

  // Already the person's and unchanged: nothing to send.
  const saved = profile(
    {
      build_volume_mm: { value: { x: 220, y: 220, z: 250 }, source: 'person' },
      nozzle_diameter_mm: { value: 0.4, source: 'person' },
      max_nozzle_c: { value: 260, source: 'person' },
      max_bed_c: { value: 110, source: 'person' },
      nozzle_material: { value: 'brass', source: 'person' },
    },
    { catalog_profile: { id: 'creality_ender_3', name: 'Creality Ender 3 (stock firmware)' } },
  );
  const savedForm = prefillProfileForm(saved, CATALOG, []);
  assert.ok(isEmptyChange(profileChange(savedForm, saved, CATALOG)));
  assert.ok(isEmptyChange(profileChange(editField(savedForm, 'nozzle_diameter_mm', 0.4), saved, CATALOG)));
  // Cleared: unset; None of these: the pick unset.
  assert.deepEqual(profileChange(editField(savedForm, 'nozzle_material', null), saved, CATALOG), { unset: ['machine.nozzle_material'], base_version: 3 });
  assert.deepEqual(profileChange(chooseCatalog(savedForm, CATALOG, null), saved, CATALOG), { unset: ['machine.catalog_profile'], base_version: 3 });
});

test('profile_form_marks_each_source: This printer and Is this right? rows', () => {
  // Nothing read yet: the connection alone.
  assert.deepEqual(readPrinterProfile(PRINTER, undefined), [{ id: 'connection', label: 'Connection', value: 'USB · COM3' }]);

  const p = profile(
    {
      build_volume_mm: { value: { x: 220, y: 220, z: 250 }, source: 'person' },
      nozzle_diameter_mm: { value: 0.4, source: 'catalog' },
      nozzle_material: { value: 'brass', source: 'catalog' },
      leveling: { value: 'mesh', source: 'detected' },
      extruder: { value: 'direct', source: 'person' },
      max_nozzle_c: { value: 260, source: 'detected' },
      max_bed_c: { value: 110, source: 'catalog' },
      firmware: { value: 'Marlin 2.1.2', source: 'detected' },
    },
    { temperature_caps: { nozzle_c: 260, bed_c: 100 } },
  );
  assert.deepEqual(readPrinterProfile(PRINTER, p), [
    { id: 'bed', label: 'Bed size', value: '220 × 220 × 250 mm', source: 'person' },
    { id: 'nozzle', label: 'Nozzle', value: '0.4 mm brass', source: 'catalog' },
    { id: 'leveling', label: 'Bed levelling', value: 'Mesh', source: 'detected' },
    { id: 'extruder', label: 'Extruder', value: 'Direct drive', source: 'person' },
    // The nozzle cap is the printer's reported maximum; the bed cap is the person's limit (never the catalog's).
    { id: 'hottest-nozzle', label: 'Hottest nozzle', value: '260°', source: 'detected' },
    { id: 'hottest-bed', label: 'Hottest bed', value: '100°', source: 'person' },
    { id: 'firmware', label: 'Firmware', value: 'Marlin 2.1.2', source: 'detected' },
    { id: 'connection', label: 'Connection', value: 'USB · COM3' },
  ]);
  // No cap known: said plainly, with no mark.
  assert.deepEqual(readPrinterProfile(PRINTER, profile()).find(f => f.id === 'hottest'), { id: 'hottest', label: 'Hottest allowed', value: 'Not set' });

  const form = prefillProfileForm(profile({ leveling: { value: 'none', source: 'detected' } }), CATALOG, ['Ender 3']);
  assert.deepEqual(readProfileForm(form), [
    { id: 'bed', label: 'Bed size', value: '220 × 220 × 250 mm', source: 'catalog' },
    { id: 'nozzle', label: 'Nozzle', value: '0.4 mm', source: 'catalog' },
    { id: 'leveling', label: 'Bed levelling', value: 'None', source: 'detected' },
    { id: 'hottest', label: 'Hottest allowed', value: 'Nozzle 260° · Bed 110°', source: 'catalog' },
  ]);
  assert.equal(hasDetected(profile()), false);
  assert.equal(hasDetected(p), true);
});

test('catalog_match_prefers_the_longest_machine_type (G-01)', () => {
  // The one catalog table the phone and the window share.
  const ids = MACHINE_PROFILES.map(c => c.id);
  assert.deepEqual(ids, ['creality_ender_3', 'creality_ender_3_pro', 'creality_ender_3_v2', 'creality_ender_3_s1']);
  const match = (...hints: (string | null | undefined)[]) => matchCatalog(MACHINE_PROFILES, hints)?.id;
  // What an Ender's stock firmware reports in M115's MACHINE_TYPE.
  assert.equal(match('Ender-3'), 'creality_ender_3');
  assert.equal(match('Ender-3 V2'), 'creality_ender_3_v2');
  assert.equal(match('Ender-3V2'), 'creality_ender_3_v2');
  assert.equal(match('Ender-3 S1'), 'creality_ender_3_s1');
  assert.equal(match('ENDER 3 PRO'), 'creality_ender_3_pro');
  // The longest match wins across every hint, whatever the order.
  assert.equal(match('Ender 3', 'Ender-3 V2'), 'creality_ender_3_v2');
  assert.equal(match('Ender-3 V2', 'Ender 3'), 'creality_ender_3_v2');
  // Words, not letters: `Ender 32` is not an Ender 3.
  assert.equal(match('Ender 32'), undefined);
  assert.equal(match('Prusa MK4', 'Marlin 2.0.8.2'), undefined);

  // The machine type reaches the hints from the profile.
  const reported = profile({
    machine_type: { value: 'Ender-3 V2', source: 'detected' },
    firmware: { value: 'Marlin 2.0.8.2', source: 'detected' },
  });
  assert.deepEqual(catalogHints('Ender 3', reported), ['Ender 3', 'Ender-3 V2', 'Marlin 2.0.8.2']);
  assert.deepEqual(catalogHints('Ender 3', profile()), ['Ender 3']);
  const form = prefillProfileForm(reported, MACHINE_PROFILES, catalogHints('Ender 3', reported));
  assert.equal(form.catalogId, 'creality_ender_3_v2');
  assert.equal(form.fields.max_bed_c.value, 100);
  assert.equal(form.fields.max_bed_c.source, 'catalog');

  // Saving a pick: the same change the form makes, with no profile read yet too.
  const v2 = MACHINE_PROFILES[2]!;
  const change = catalogChange(v2, MACHINE_PROFILES, undefined, 'prn_1');
  assert.deepEqual(change.set?.['machine.catalog_profile'], { id: v2.id, name: v2.label, ...v2.values });
  assert.equal(change.set?.['identity.model'], 'Ender 3 V2');
  assert.equal(change.set?.['machine.max_nozzle_c'], 255);
  assert.deepEqual(
    catalogChange(v2, MACHINE_PROFILES, reported, 'prn_1'),
    profileChange(chooseCatalog(prefillProfileForm(reported, MACHINE_PROFILES, []), MACHINE_PROFILES, v2.id), reported, MACHINE_PROFILES),
  );
});

test('profile_change_sends_base_version (G-04): every profile change carries the version the form was filled from', () => {
  const reported = profile({ leveling: { value: 'none', source: 'detected' } }, { version: 7 });
  const form = prefillProfileForm(reported, CATALOG, ['Ender 3']);
  assert.equal(profileChange(form, reported, CATALOG).base_version, 7);
  assert.equal(profileChange(editField(form, 'leveling', 'manual'), reported, CATALOG).base_version, 7);
  // A catalog pick is the same change, with the same version.
  assert.equal(catalogChange(ENDER3, CATALOG, reported, 'prn_1').base_version, 7);
  // No profile read yet: only a layer nothing changed is at 0, so a moved one is a conflict.
  assert.equal(catalogChange(ENDER3, CATALOG, undefined, 'prn_1').base_version, 0);
  // Nothing to change: nothing to send, no version either.
  const none = profileChange(prefillProfileForm(profile({}, { version: 7 }), CATALOG, []), profile({}, { version: 7 }), CATALOG);
  assert.deepEqual(none, {});
  assert.ok(isEmptyChange(none));

  // A conflict: the values now, read again, give the next change its version.
  assert.equal(isVersionConflict(Object.assign(new Error('the layer is at version 8, not 7'), { code: 'version_conflict' })), true);
  assert.equal(isVersionConflict(Object.assign(new Error('over'), { code: 'over_cap' })), false);
  assert.equal(isVersionConflict(new Error('plain')), false);
  assert.equal(isVersionConflict(undefined), false);
  assert.match(PROFILE_CHANGED_WORDS, /values now/);
  const now = profile({ leveling: { value: 'mesh', source: 'detected' } }, { version: 8 });
  const again = prefillProfileForm(now, CATALOG, ['Ender 3']);
  assert.equal(again.fields.leveling.value, 'mesh');
  assert.equal(profileChange(again, now, CATALOG).base_version, 8);
});
