// Adding a USB printer from the phone (printers-api.md, "Finding printers",
// "Machine profiles"): scan, pick a port, name it, the Ender 3 profile
// switch, add; then the safety-limits card. Errors are shown as the PC
// words them. These are the person's own screens: nothing goes to the
// Assistant.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { MACHINE_PROFILES, USB_BAUD } from '../src/ui/AddPrinter.ts';
import { PC_UNREACHABLE_MESSAGE } from '../src/api/client.ts';
import { TransportError } from '../src/api/transport.ts';
import type { PinnedRequest, PinnedResponse } from '../src/api/transport.ts';
import type { FoundPrinter, PrinterSettingsDoc, ScanResponse } from '../src/api/types.ts';
import { mountApp } from '../testkit/app.ts';
import type { TestApp } from '../testkit/app.ts';
import { CREDENTIAL, FakePc } from '../testkit/fake-pc.ts';
import { fire, isDisabled, press, textOf } from '../testkit/render.ts';
import { openPrinters } from './nav.ts';

const ENDER3 = MACHINE_PROFILES[0].settings;

function usb(port: string, extra: Partial<FoundPrinter> = {}): FoundPrinter {
  return {
    device_id: 'dev_01PC',
    discovery_key: `usb:${port}`,
    transport: 'usb',
    driver: 'marlin_usb',
    name: null,
    model: null,
    address: port,
    added_printer_id: null,
    ...extra,
  };
}

function json(status: number, value: unknown): PinnedResponse {
  return { status, body: JSON.stringify(value) };
}

function error(status: number, code: string, message: string): PinnedResponse {
  return json(status, { error: { code, message } });
}

/** The fake PC with the scan and add routes, as services/api answers them. */
class AddPc extends FakePc {
  scan: PinnedResponse = json(200, {
    found: [usb('COM3', { name: 'USB-SERIAL CH340' }), usb('COM4', { added_printer_id: 'prn_ender3' })],
  } satisfies ScanResponse);
  /** Set to refuse the add. */
  addError?: PinnedResponse;
  /** Set to refuse the profile change. */
  patchError?: PinnedResponse;

  override async request(r: PinnedRequest): Promise<PinnedResponse> {
    const url = new URL(r.url);
    const mine =
      (r.method === 'POST' && (url.pathname === '/v1/printers/scan' || url.pathname === '/v1/printers')) ||
      (r.method === 'PATCH' && url.pathname === '/v1/settings/printer/prn_new');
    if (!mine) return super.request(r);
    if (this.unreachable) throw new TransportError('unreachable', 'no route to host');
    if (r.fingerprint !== this.certificate) throw new TransportError('certificate_mismatch', 'pin');
    this.requests.push({ method: r.method, path: url.pathname, headers: { ...r.headers }, body: r.body, fingerprint: r.fingerprint });
    if (!this.paired || r.headers.Authorization !== `Bearer ${CREDENTIAL}`) return error(401, 'unauthenticated', 'no');
    if (url.pathname === '/v1/printers/scan') return this.scan;
    if (r.method === 'POST') {
      if (this.addError) return this.addError;
      const body = JSON.parse(r.body ?? '{}') as { name: string; device_id: string; driver: string; connection: never };
      const printer = {
        printer_id: 'prn_new',
        device_id: body.device_id,
        name: body.name,
        driver: body.driver,
        connection: body.connection,
        discovery_key: null,
        state: null,
        local_settings: null,
        telemetry: null,
      };
      this.printers.push(printer);
      this.settingsDocs.prn_new = newDoc(null);
      return json(201, { printer, access_code_relayed: false });
    }
    if (this.patchError) return this.patchError;
    const change = JSON.parse(r.body ?? '{}') as { set: Record<string, unknown> };
    this.settingsDocs.prn_new = newDoc(change.set['machine.max_nozzle_c'] as number);
    return json(200, { version: 1, writes: [], settings: this.settingsDocs.prn_new });
  }
}

function newDoc(maxNozzle: number | null): PrinterSettingsDoc {
  return {
    scope: 'printer',
    id: 'prn_new',
    version: maxNozzle === null ? 0 : 1,
    layer: {},
    resolved: {
      approval_mode: 'always_ask',
      safety: { max_nozzle_c: null, max_bed_c: null, require_bed_clear: true },
      auto_approve: { bed_clear_ack: null },
      machine: { max_nozzle_c: maxNozzle, max_bed_c: maxNozzle === null ? null : 110 },
    },
    violations: [],
    local: { allow_auto_approve: false },
  };
}

/** The app with the add-printer screen open (menu → Printers → Add printer). */
async function openAdd(pc: AddPc): Promise<TestApp> {
  const app = await mountApp({ paired: true, pc });
  await openPrinters(app.view);
  await press(app.view.find('printers:add'));
  assert.ok(app.view.find('add-printer'));
  return app;
}

function calls(pc: FakePc): string[] {
  return pc.actions.map(r => `${r.method} ${r.path}`);
}

test('add printer: scan, pick a port, name, add', async () => {
  const pc = new AddPc();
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
  assert.match(textOf(com4), /COM4/);
  assert.match(textOf(com4), /Added/);
  assert.equal(isDisabled(com4), true);
  await press(com4);
  assert.equal(app.view.find('add-printer:form'), undefined);

  await press(com3);
  assert.equal(app.view.find('add-printer:name')?.props.value, 'Ender 3');
  await fire(app.view.find('add-printer:name'), 'onChangeText', 'Workshop Ender');
  await press(app.view.find('add-printer:add'));

  assert.deepEqual(calls(pc), ['POST /v1/printers/scan', 'POST /v1/printers', 'PATCH /v1/settings/printer/prn_new']);
  const [, add, patch] = pc.actions.map(r => JSON.parse(r.body ?? '{}'));
  assert.deepEqual(add, {
    device_id: 'dev_01PC',
    name: 'Workshop Ender',
    driver: 'marlin_usb',
    connection: { kind: 'usb', port: 'COM3', baud: USB_BAUD },
    discovery_key: 'usb:COM3',
  });
  assert.equal(USB_BAUD, 115200);
  // The profile is one ordinary settings change, with no version to race.
  assert.deepEqual(patch, { set: ENDER3 });

  // Then the safety-limits card for the new printer shows its caps.
  assert.match(textOf(app.view.find('add-printer')), /Safety limits · Workshop Ender/);
  assert.match(textOf(app.view.find('add-printer:done')), /Workshop Ender is added/);
  const nozzle = app.view.find('a2ui:root:nozzle');
  assert.equal(nozzle?.props.value, '260');
  const bed = app.view.find('a2ui:root:bed');
  assert.equal(bed?.props.value, '110');
  // Nothing went to the Assistant.
  assert.equal(pc.framesFromApp.length, 0);

  await press(app.view.find('add-printer:back'));
  assert.ok(app.view.find('chat'));
  // The new printer has its chip.
  assert.match(textOf(app.view.find('chip:prn_new')), /Workshop Ender/);
  await app.view.unmount();
});

test('add printer: the entry point sits under the printers too', async () => {
  const app = await mountApp({ paired: true, pc: new AddPc() });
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

test('add printer: the profile toggle', async () => {
  // One profile, with exactly the Ender 3's facts.
  assert.equal(MACHINE_PROFILES.length, 1);
  assert.equal(MACHINE_PROFILES[0].label, 'Creality Ender 3 (stock firmware)');
  assert.deepEqual(ENDER3, {
    'machine.build_volume_mm': { x: 220, y: 220, z: 250 },
    'machine.nozzle_diameter_mm': 0.4,
    'machine.max_nozzle_c': 260,
    'machine.max_bed_c': 110,
    'identity.make': 'Creality',
    'identity.model': 'Ender 3',
  });

  const pc = new AddPc();
  const app = await openAdd(pc);
  await press(app.view.find('add-printer:port:usb:COM3'));
  const toggle = app.view.find('add-printer:profile');
  assert.equal(toggle?.props.role, 'switch');
  assert.deepEqual(toggle?.props.accessibilityState, { checked: true });
  assert.match(textOf(toggle), /Creality Ender 3 \(stock firmware\)/);
  await press(toggle);
  assert.deepEqual(app.view.find('add-printer:profile')?.props.accessibilityState, { checked: false });
  assert.match(textOf(app.view.find('add-printer:form')), /will not heat or print until you set them/);
  await press(app.view.find('add-printer:add'));
  // Off: the printer is added and nothing else is changed.
  assert.deepEqual(calls(pc), ['POST /v1/printers/scan', 'POST /v1/printers']);
  assert.ok(app.view.find('add-printer:done'));
  await app.view.unmount();
});

test('add printer: errors shown as they come', async () => {
  // The scan itself refused.
  const pc = new AddPc();
  pc.scan = error(403, 'tray_only', 'Only the tray can do that.');
  const app = await openAdd(pc);
  await press(app.view.find('add-printer:scan'));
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
  await press(app.view.find('add-printer:port:usb:COM3'));
  pc.addError = error(409, 'bridge_offline', 'the bridge is not connected; nothing was stored, try again when it is online');
  await press(app.view.find('add-printer:add'));
  assert.equal(textOf(app.view.find('add-printer:error')), 'the bridge is not connected; nothing was stored, try again when it is online');
  assert.ok(app.view.find('add-printer:port:usb:COM3'));
  assert.equal(app.view.find('add-printer:done'), undefined);

  // An empty name cannot be sent.
  await fire(app.view.find('add-printer:name'), 'onChangeText', '   ');
  assert.equal(isDisabled(app.view.find('add-printer:add')), true);
  await fire(app.view.find('add-printer:name'), 'onChangeText', 'Ender 3');

  // Added, but the profile refused: said so, and the printer stays added.
  pc.addError = undefined;
  pc.patchError = error(422, 'invalid_value', 'machine.max_nozzle_c: out of range');
  await press(app.view.find('add-printer:add'));
  assert.ok(app.view.find('add-printer:done'));
  assert.match(textOf(app.view.find('add-printer:profile-error')), /Ender 3 was added, but the Creality Ender 3 \(stock firmware\) profile was not saved: machine.max_nozzle_c: out of range/);
  await app.view.unmount();

  // The PC out of reach.
  const far = new AddPc();
  const b = await openAdd(far);
  far.unreachable = true;
  await press(b.view.find('add-printer:scan'));
  assert.equal(textOf(b.view.find('add-printer:error')), PC_UNREACHABLE_MESSAGE);
  await b.view.unmount();
});
