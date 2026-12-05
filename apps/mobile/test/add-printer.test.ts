// Adding a USB printer from the phone (app-ui.md, "Add printer";
// printers-api.md, "Finding printers", "Printer profile"): step 1 scans and
// adds the tapped printer with a default name; step 2, `Is this right?`,
// shows the profile as the printer reported it, prefilled from the catalog,
// with the name editable; then the printer page. Errors are shown as the PC
// words them. These are the person's own screens: nothing goes to the
// Assistant.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { addable, defaultName, MACHINE_PROFILES, parseTyped, readUntilReported, USB_BAUD } from '../src/ui/AddPrinter.ts';
import { PC_UNREACHABLE_MESSAGE } from '../src/api/client.ts';
import type { PrinterProfile } from '../src/api/types.ts';
import { mountApp } from '../testkit/app.ts';
import type { TestApp } from '../testkit/app.ts';
import type { FakePc } from '../testkit/fake-pc.ts';
import { fire, isDisabled, press, textOf } from '../testkit/render.ts';
import { ENDER3_CHANGE, error, FramePc, network, profileOf, reportedEnder3, usb } from './frame-pc.ts';
import { openPrinters } from './nav.ts';

function json(status: number, value: unknown): { status: number; body: string } {
  return { status, body: JSON.stringify(value) };
}

/** A PC with an added Ender 3 on COM4 and a new one on COM3. */
function addPc(): FramePc {
  const pc = new FramePc();
  pc.scan = json(200, { found: [usb('COM3', { name: 'USB-SERIAL CH340', model: 'Ender-3' }), usb('COM4', { added_printer_id: 'prn_ender3' })] });
  return pc;
}

/** The app with the add-printer screen open (menu → Printers → Add printer). */
async function openAdd(pc: FramePc): Promise<TestApp> {
  const app = await mountApp({ paired: true, pc });
  await openPrinters(app.view);
  await press(app.view.find('printers:add'));
  assert.ok(app.view.find('add-printer'));
  return app;
}

function calls(pc: FakePc): string[] {
  return pc.actions.map(r => `${r.method} ${r.path}`);
}

test('add printer: scan, tap to add, Is this right?, Looks right, the printer page', async () => {
  const pc = addPc();
  pc.printers = [];
  const app = await mountApp({ paired: true, pc });
  // With no printers, the header's one chip is the entry point.
  assert.match(textOf(app.view.find('chip:add-printer')), /Add a printer/);
  assert.equal(app.view.find('header:stop'), undefined, 'no printer, no Stop');
  await press(app.view.find('chip:add-printer'));

  // Find your printer: the scan starts on its own.
  assert.match(textOf(app.view.find('add-printer:screen')), /Find your printer/);
  const com3 = app.view.find('add-printer:port:usb:COM3');
  const com4 = app.view.find('add-printer:port:usb:COM4');
  assert.match(textOf(com3), /USB-SERIAL CH340.*USB · COM3.*New/);
  // Already added: greyed out and not offered.
  assert.match(textOf(com4), /COM4.*Added/);
  assert.equal(isDisabled(com4), true);
  await press(com4);
  assert.deepEqual(calls(pc), ['POST /v1/printers/scan']);

  // A tap on a new one adds it at once, with a default name.
  await press(com3);
  const [, add] = pc.actions.map(r => JSON.parse(r.body ?? '{}'));
  assert.deepEqual(add, {
    device_id: 'dev_01PC',
    name: 'Ender 3',
    driver: 'marlin_usb',
    connection: { kind: 'usb', port: 'COM3', baud: USB_BAUD },
    discovery_key: 'usb:COM3',
  });
  assert.equal(USB_BAUD, 115200);

  // Is this right?: what the printer reported, the catalog's for the rest, each with its source.
  const screen = app.view.find('add-printer:screen');
  assert.match(textOf(screen), /Is this right\?/);
  assert.match(textOf(app.view.find('add-printer:confirm')), /Creality Ender 3 \(stock firmware\) on USB\. We read this from the printer\./);
  assert.equal(app.view.find('add-printer:name')?.props.value, 'Ender 3');
  assert.match(textOf(app.view.find('add-printer:profile:bed')), /Bed size.*220 × 220 × 250 mm.*Usual for this model/);
  assert.match(textOf(app.view.find('add-printer:profile:leveling')), /Bed levelling.*None.*From printer/);
  assert.match(textOf(app.view.find('add-printer:profile:hottest')), /Nozzle 260° · Bed 110°.*Usual for this model/);
  assert.ok(app.view.find('add-printer:change'));

  await fire(app.view.find('add-printer:name'), 'onChangeText', 'Workshop Ender');
  await press(app.view.find('add-printer:looks-right'));
  assert.deepEqual(calls(pc), ['POST /v1/printers/scan', 'POST /v1/printers', 'PATCH /v1/settings/printer/prn_new']);
  const patch = JSON.parse(pc.actions[2].body ?? '{}');
  assert.deepEqual(patch, { set: { ...ENDER3_CHANGE.set, 'identity.name': 'Workshop Ender' }, base_version: 4 });
  // The phone's own credential: the person, not an agent grant.
  assert.match(pc.actions[2].headers.Authorization, /^Bearer rfp\./);
  // Nothing went to the Assistant.
  assert.equal(pc.framesFromApp.length, 0);

  // The printer page opens next, and Back goes where Add printer was opened from.
  assert.ok(app.view.find('printer:prn_new'));
  assert.ok(app.view.find('chip:prn_new'));
  await press(app.view.find('back'));
  assert.ok(app.view.find('chat'));
  await app.view.unmount();
});

test('add printer: the entry point sits under the printers too', async () => {
  const app = await mountApp({ paired: true, pc: addPc() });
  await openPrinters(app.view);
  assert.ok(app.view.find('printers:prn_ender3'));
  assert.equal(app.view.find('printers:none'), undefined);
  await press(app.view.find('printers:add'));
  assert.ok(app.view.find('add-printer:scan'));
  // Not listed?: short help.
  assert.equal(app.view.find('add-printer:help-text'), undefined);
  await press(app.view.find('add-printer:help'));
  assert.match(textOf(app.view.find('add-printer:help-text')), /USB data cable/);
  await press(app.view.find('back'));
  assert.ok(app.view.find('printers:prn_ender3'));
  await app.view.unmount();
});

test('add printer: the default name and the catalog', () => {
  // The catalog (printers-api.md, "The catalog"; G-01): the Ender 3 first, with exactly its facts.
  assert.deepEqual(MACHINE_PROFILES.map(c => c.id), ['creality_ender_3', 'creality_ender_3_pro', 'creality_ender_3_v2', 'creality_ender_3_s1']);
  assert.deepEqual(MACHINE_PROFILES[0], {
    id: 'creality_ender_3',
    label: 'Creality Ender 3 (stock firmware)',
    make: 'Creality',
    model: 'Ender 3',
    match: ['Ender 3'],
    values: { build_volume_mm: { x: 220, y: 220, z: 250 }, nozzle_diameter_mm: 0.4, max_nozzle_c: 260, max_bed_c: 110, heated_bed: true },
  });
  assert.equal(defaultName(usb('COM3', { name: 'USB-SERIAL CH340' })), '3D printer'); // never a guessed model: no catalog profile is suggested
  assert.equal(defaultName(usb('COM3', { model: 'ENDER-3' })), 'Ender 3');
  assert.equal(defaultName(usb('COM3', { model: 'Prusa MK3S' })), 'Prusa MK3S');
  // The longest match: an Ender 3 V2 is never named an Ender 3.
  assert.equal(defaultName(usb('COM3', { model: 'Ender-3 V2' })), 'Ender 3 V2');
});

test('add printer: Change something opens the profile form in place; Done keeps a changed name', async () => {
  const pc = addPc();
  const app = await openAdd(pc);
  await press(app.view.find('add-printer:port:usb:COM3'));
  await press(app.view.find('add-printer:change'));
  // The SettingsCard's profile form, the same card as everywhere.
  assert.ok(app.view.byTestId(/^card:SettingsCard:local:settings:prn_new:machine_profile$/)[0]);
  assert.equal(app.view.find('add-printer:looks-right'), undefined);
  await fire(app.view.find('add-printer:name'), 'onChangeText', 'Left Ender');
  await press(app.view.find('add-printer:done'));
  assert.deepEqual(calls(pc).slice(2), ['PATCH /v1/settings/printer/prn_new']);
  assert.deepEqual(JSON.parse(pc.actions[2].body ?? '{}'), { set: { 'identity.name': 'Left Ender' } });
  assert.ok(app.view.find('printer:prn_new'));
  await app.view.unmount();

  // Done with nothing changed sends nothing.
  const quiet = addPc();
  const b = await openAdd(quiet);
  await press(b.view.find('add-printer:port:usb:COM3'));
  await press(b.view.find('add-printer:change'));
  await press(b.view.find('add-printer:done'));
  assert.deepEqual(calls(quiet), ['POST /v1/printers/scan', 'POST /v1/printers']);
  assert.ok(b.view.find('printer:prn_new'));
  await b.view.unmount();
});

test('add printer: errors shown as they come', async () => {
  // The scan itself refused.
  const pc = addPc();
  pc.scan = error(403, 'tray_only', 'Only the tray can do that.');
  const app = await openAdd(pc);
  assert.equal(textOf(app.view.find('add-printer:error')), 'Only the tray can do that.');

  // No bridge: the server's note, and nothing to pick.
  pc.scan = json(200, { found: [], note: 'The Refab tray on your PC is not connected, so no USB ports could be listed.' });
  await press(app.view.find('add-printer:scan'));
  assert.equal(app.view.find('add-printer:error'), undefined);
  assert.match(textOf(app.view.find('add-printer:note')), /tray on your PC is not connected/);
  assert.equal(app.view.byTestId(/^add-printer:port:/).length, 0);

  // Nothing found, no note: a plain hint.
  pc.scan = json(200, { found: [] });
  await press(app.view.find('add-printer:scan'));
  assert.match(textOf(app.view.find('add-printer:none')), /No USB printers found/);

  // The bridge went away before the add: the server's words, and the list stays.
  pc.scan = json(200, { found: [usb('COM3')] });
  await press(app.view.find('add-printer:scan'));
  pc.addError = error(409, 'bridge_offline', 'the bridge is not connected; nothing was stored, try again when it is online');
  await press(app.view.find('add-printer:port:usb:COM3'));
  assert.equal(textOf(app.view.find('add-printer:error')), 'the bridge is not connected; nothing was stored, try again when it is online');
  assert.ok(app.view.find('add-printer:port:usb:COM3'));

  // Added: an empty name cannot be saved.
  pc.addError = undefined;
  await press(app.view.find('add-printer:port:usb:COM3'));
  await fire(app.view.find('add-printer:name'), 'onChangeText', '   ');
  assert.equal(isDisabled(app.view.find('add-printer:looks-right')), true);
  await fire(app.view.find('add-printer:name'), 'onChangeText', 'Ender 3');

  // The change refused: the server's words, the printer stays added, nothing moves on.
  pc.patchError = error(422, 'invalid_value', 'machine.max_nozzle_c: out of range');
  await press(app.view.find('add-printer:looks-right'));
  assert.equal(textOf(app.view.find('add-printer:error')), 'machine.max_nozzle_c: out of range');
  assert.ok(app.view.find('add-printer:looks-right'));
  assert.equal(app.view.find('printer:prn_new'), undefined);
  await app.view.unmount();

  // The profile cannot be read: said so, and Looks right waits for it.
  const unread = addPc();
  unread.failing.add('profile');
  const c = await openAdd(unread);
  await press(c.view.find('add-printer:port:usb:COM3'));
  assert.equal(textOf(c.view.find('add-printer:error')), 'profile unavailable');
  assert.equal(isDisabled(c.view.find('add-printer:looks-right')), true);
  assert.ok(c.view.find('add-printer:change'));
  await c.view.unmount();

  // The PC out of reach.
  const far = addPc();
  const b = await openAdd(far);
  far.unreachable = true;
  await press(b.view.find('add-printer:scan'));
  assert.equal(textOf(b.view.find('add-printer:error')), PC_UNREACHABLE_MESSAGE);
  await b.view.unmount();
});

test('add printer: step 2 reads the profile again until the printer has reported', async () => {
  const reads: PrinterProfile[] = [profileOf('prn_new'), profileOf('prn_new'), reportedEnder3('prn_new'), reportedEnder3('prn_new')];
  const shown: PrinterProfile[] = [];
  const waits: number[] = [];
  let n = 0;
  const failed = await readUntilReported({
    read: async () => reads[n++],
    every: 2000,
    wait: async ms => waits.push(ms),
    live: () => true,
    onProfile: p => shown.push(p),
  });
  assert.equal(failed, undefined);
  assert.equal(n, 3, 'it stops once a value comes from the printer');
  assert.deepEqual(waits, [2000, 2000]);
  assert.equal(shown.at(-1)?.values.firmware.source, 'detected');

  // A printer that never reports: at most eight reads, then what is known.
  let quiet = 0;
  assert.equal(
    await readUntilReported({ read: async () => (quiet++, profileOf('prn_new')), every: 2000, wait: async () => undefined, live: () => true, onProfile: () => undefined }),
    undefined,
  );
  assert.equal(quiet, 8);

  // Every read failing: the last error; the screen gone: no more reads.
  const err = new Error('profile unavailable');
  assert.equal(await readUntilReported({ read: async () => Promise.reject(err), every: 0, wait: async () => undefined, live: () => true, onProfile: () => undefined }), err);
  let after = 0;
  await readUntilReported({ read: async () => (after++, profileOf('prn_new')), every: 2000, wait: async () => undefined, live: () => after === 0, onProfile: () => undefined });
  assert.equal(after, 1);
});

test('add printer: a network printer from the scan, with its API key in the secure field', async () => {
  const pc = addPc();
  const KEY = 'v0ron-k3y-from-the-phone';
  pc.scan = json(200, {
    found: [
      network('192.168.1.50:7125', { needs_key: true, name: 'voron' }),
      network('192.168.1.51:7125', { discovery_key: 'net:moonraker:slow', checked: false, name: 'slow' }),
    ],
  });
  const app = await openAdd(pc);
  const voron = app.view.find('add-printer:port:net:moonraker:192.168.1.50:7125');
  assert.match(textOf(voron), /voron.*Network · 192\.168\.1\.50:7125.*needs its API key/);
  // Unchecked: shown, not addable until its address is checked.
  const slow = app.view.find('add-printer:port:net:moonraker:slow');
  assert.match(textOf(slow), /type its address/);
  assert.equal(isDisabled(slow), true);

  // The tap asks for the key first; nothing is sent yet.
  await press(voron);
  assert.deepEqual(calls(pc), ['POST /v1/printers/scan']);
  const field = app.view.find('add-printer:key');
  assert.equal(field?.props.secureTextEntry, true);
  assert.equal(field?.props.autoComplete, 'off');
  assert.equal(isDisabled(app.view.find('add-printer:key-add')), true);
  await fire(field, 'onChangeText', KEY);
  await press(app.view.find('add-printer:key-add'));

  // Sent once, inside the add, with the connection from the entry.
  assert.deepEqual(calls(pc), ['POST /v1/printers/scan', 'POST /v1/printers']);
  assert.deepEqual(JSON.parse(pc.actions[1].body ?? '{}'), {
    device_id: 'dev_01PC',
    name: '3D printer',
    driver: 'moonraker',
    connection: { kind: 'network', host: '192.168.1.50', port: 7125 },
    discovery_key: 'net:moonraker:192.168.1.50:7125',
    access_code: KEY,
  });
  // Then Is this right?, on the network; the key is nowhere on screen.
  assert.match(textOf(app.view.find('add-printer:confirm')), /on the network/);
  assert.ok(!textOf(app.view.find('add-printer:screen')).includes(KEY));
  assert.equal(app.view.find('add-printer:key'), undefined);
  assert.equal(pc.framesFromApp.length, 0, 'nothing went to the Assistant');
  await app.view.unmount();
});

test('add printer: a typed address is checked by the PC, then added like a found one', async () => {
  const pc = addPc();
  pc.scan = json(200, { found: [] });
  const app = await openAdd(pc);
  await press(app.view.find('add-printer:help'));

  // Not an address: said so, nothing sent.
  await fire(app.view.find('add-printer:address'), 'onChangeText', 'http://192.168.1.60/');
  await press(app.view.find('add-printer:check'));
  assert.match(textOf(app.view.find('add-printer:error')), /Type the printer's address/);
  assert.deepEqual(calls(pc), ['POST /v1/printers/scan']);

  // Refused by the PC: its words.
  pc.probe = error(422, 'invalid_value', 'only an address on your private local network is allowed');
  await fire(app.view.find('add-printer:address'), 'onChangeText', '8.8.8.8');
  await press(app.view.find('add-printer:check'));
  assert.equal(textOf(app.view.find('add-printer:error')), 'only an address on your private local network is allowed');

  // Found: a typed, checked entry that needs no key, added at once.
  pc.probe = json(200, { found: network('192.168.1.60:7125', { discovery_key: 'net:moonraker:typed', source: 'typed', name: 'ender-klipper' }) });
  await fire(app.view.find('add-printer:address'), 'onChangeText', '192.168.1.60');
  await press(app.view.find('add-printer:check'));
  const probe = pc.actions.at(-1);
  assert.equal(`${probe?.method} ${probe?.path}`, 'POST /v1/printers/probe');
  assert.deepEqual(JSON.parse(probe?.body ?? '{}'), { device_id: 'dev_01PC', host: '192.168.1.60' });
  const row = app.view.find('add-printer:port:net:moonraker:typed');
  assert.match(textOf(row), /ender-klipper.*Network · 192\.168\.1\.60:7125.*New/);
  await press(row);
  const add = JSON.parse(pc.actions.at(-1)?.body ?? '{}');
  assert.deepEqual(add.connection, { kind: 'network', host: '192.168.1.60', port: 7125 });
  assert.equal(add.access_code, undefined);
  assert.ok(app.view.find('add-printer:confirm'));
  await app.view.unmount();
});

test('add printer: typed addresses', () => {
  assert.deepEqual(parseTyped('192.168.1.50'), { host: '192.168.1.50' });
  assert.deepEqual(parseTyped(' voron.local:7125 '), { host: 'voron.local', port: 7125 });
  assert.deepEqual(parseTyped('[fd12::50]:80'), { host: 'fd12::50', port: 80 });
  assert.deepEqual(parseTyped('fd12::50'), { host: 'fd12::50' });
  for (const bad of ['', 'http://x', 'a/b', 'u@h', 'h:0', 'h:70000', 'h:x']) assert.equal(parseTyped(bad), undefined, bad);
  assert.equal(addable(network('192.168.1.50:7125', { checked: false })), false);
  assert.equal(addable(network('192.168.1.50:7125', { added_printer_id: 'prn_x' })), false);
  assert.equal(addable(network('192.168.1.50:7125')), true);
});
