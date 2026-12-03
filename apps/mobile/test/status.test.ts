// What the status strip showed, now in the header's chips and each
// printer's sheet (app-ui.md); degraded mode and the unreachable PC.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { lastSeenLabel, stateOf, switchesLabel } from '../src/status/strip.ts';
import { mountApp, pairedStorage } from '../testkit/app.ts';
import { FakePc, NOW_S, QR } from '../testkit/fake-pc.ts';
import { fire, flush, isDisabled, press, textOf } from '../testkit/render.ts';
import { backToChat, openMenu, openPrinter, openSettings } from './nav.ts';

test('status_strip_shows_last_seen_and_both_auto_approve_switches', async () => {
  const pc = new FakePc();
  // The Mk4: mode on in the app, but the tray's tick is off on the PC.
  pc.settingsDocs.prn_mk4.local = { allow_auto_approve: false };
  pc.printers[1].local_settings = { allow_auto_approve: false };
  const { view } = await mountApp({ paired: true, pc });

  // The header's chips: name and one short status.
  assert.match(textOf(view.find('chip:prn_ender3')), /Ender 3.*Printing 42%/);
  assert.match(textOf(view.find('chip:prn_mk4')), /Workshop Mk4.*Idle/);

  // The sheet: everything the strip showed.
  await openPrinter(view, 'prn_ender3');
  assert.match(textOf(view.find('printer:prn_ender3:state')), /Printing · 42%/);
  assert.match(textOf(view.find('printer:prn_ender3:temps')), /Nozzle 200\/200 °C · Bed 60\/60 °C/);
  assert.equal(textOf(view.find('printer:prn_ender3:last-seen')), 'Last seen: 2 min ago');
  assert.equal(textOf(view.find('printer:prn_ender3:switches')), 'Auto-approve · mode: off · PC: off');

  await openPrinter(view, 'prn_mk4');
  assert.match(textOf(view.find('printer:prn_mk4:state')), /Ready/);
  assert.equal(textOf(view.find('printer:prn_mk4:last-seen')), 'Last seen: 2 min ago');
  assert.equal(textOf(view.find('printer:prn_mk4:switches')), 'Auto-approve · mode: on · PC: off');
  await view.unmount();
});

test('status_strip_shows_last_seen_and_both_auto_approve_switches: labels', () => {
  assert.equal(switchesLabel('auto_approve', true), 'Auto-approve · mode: on · PC: on');
  assert.equal(switchesLabel('always_ask', true), 'Auto-approve · mode: off · PC: on');
  assert.equal(switchesLabel(null, null), 'Auto-approve · mode: ? · PC: ?');
  assert.equal(lastSeenLabel(null, false, NOW_S), 'Last seen: never');
  assert.equal(lastSeenLabel(NOW_S - 5, true, NOW_S), 'Last seen: just now');
  assert.equal(lastSeenLabel(NOW_S - 7200, false, NOW_S), 'Last seen: 2 h ago');
  assert.equal(lastSeenLabel(NOW_S - 3 * 86400, false, NOW_S), 'Last seen: 3 d ago');
  assert.deepEqual(stateOf({ kind: 'paused', reason: 'runout' }, true), { label: 'Paused: filament ran out', tone: 'attention' });
  assert.deepEqual(stateOf({ kind: 'idle' }, false), { label: 'PC bridge offline', tone: 'offline' });
});

test('degraded_mode_when_assistant_unavailable: the model is down', async () => {
  const { view, pc } = await mountApp({ paired: true });
  pc.push({ type: 'assistant.status', available: true });
  await flush();
  assert.equal(view.find('degraded'), undefined);
  assert.equal(isDisabled(view.find('chat:upload')), false);

  pc.push({ type: 'assistant.status', available: false, reason: 'model_unreachable' });
  await flush();
  const notice = textOf(view.find('degraded'));
  assert.match(notice, /can't reach its model/);
  assert.match(notice, /Printer status, approvals, Stop and the kill switch still work/);
  // Chat is off; everything that does not need the model still works.
  await fire(view.find('chat:input'), 'onChangeText', 'print the cube');
  assert.equal(view.find('chat:input')?.props.editable, false);
  assert.equal(isDisabled(view.find('chat:send')), true);
  assert.equal(isDisabled(view.find('chat:upload')), true);
  assert.ok(view.find('chip:prn_ender3'));
  assert.equal(isDisabled(view.find('header:stop')), false);
  pc.push({ type: 'event', event: { event_id: 'e', at: '2030-03-17T17:46:40Z', kind: 'job.awaiting_approval', title: 'Approval needed', approval_request_id: 'apr_mk4' } });
  await flush();
  await press(view.find('event:e:review'));
  await press(view.byTestId(/^a2ui:.*:approve$/)[0]);
  assert.deepEqual(pc.actions.map(r => r.path), ['/v1/jobs/job_clip/approve']);
  assert.equal(pc.framesFromApp.length, 0);

  // The kill switch, the settings and the key input are still reachable.
  await openMenu(view);
  assert.equal(isDisabled(view.find('kill-switch')), false);
  await openSettings(view);
  assert.ok(view.find('api-key:control'));
  await backToChat(view);
  await view.unmount();
});

test('degraded_mode_when_assistant_unavailable: no API key, and no Assistant on the PC', async () => {
  const a = await mountApp({ paired: true });
  a.pc.push({ type: 'assistant.status', available: false, reason: 'no_api_key' });
  await flush();
  assert.match(textOf(a.view.find('degraded')), /needs your model API key/);
  await a.view.unmount();

  const pc = new FakePc();
  pc.socketMode = 'refuse';
  const b = await mountApp({ paired: true, pc });
  assert.match(textOf(b.view.find('degraded')), /not available on this PC/);
  assert.ok(b.view.find('chip:prn_mk4'));
  await b.view.unmount();
});

test('pc_unreachable_says_same_network_needed: a paired phone on another network', async () => {
  const pc = new FakePc();
  const storage = await pairedStorage(pc);
  pc.unreachable = true;
  const { view } = await mountApp({ paired: true, pc, storage });
  const text = textOf(view.find('connection'));
  assert.match(text, /same network/);
  assert.match(text, /same Wi-Fi/);
  // Still paired: the credential is kept, and the kill switch is there.
  assert.equal(storage.items.size, 1);
  await openMenu(view);
  assert.equal(isDisabled(view.find('kill-switch')), false);
  await view.unmount();
});

test('pc_unreachable_says_same_network_needed: when pairing', async () => {
  const pc = new FakePc();
  pc.unreachable = true;
  const { view } = await mountApp({ paired: false, pc });
  await fire(view.find('pairing:scanner'), 'onScanned', QR);
  assert.match(textOf(view.find('pairing:error')), /same network/);
  await view.unmount();
});
