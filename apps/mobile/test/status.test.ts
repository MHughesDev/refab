// What the status strip showed, now in the header's chips and each
// printer's page (app-ui.md); degraded mode and the unreachable PC.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { approvalLabel, lastSeenLabel, stateOf } from '../src/status/strip.ts';
import { mountApp, pairedStorage } from '../testkit/app.ts';
import { FakePc, NOW_S, QR } from '../testkit/fake-pc.ts';
import { fire, flush, isDisabled, press, textOf } from '../testkit/render.ts';
import { withAssistant } from './assistant-pc.ts';
import { backToChat, openAssistantAdvanced, openMenu, openPrinter } from './nav.ts';

test('status_strip_shows_last_seen_and_both_auto_approve_switches', async () => {
  const pc = new FakePc();
  // The Mk4: mode on in the app, but the tray's tick is off on the PC.
  pc.settingsDocs.prn_mk4.local = { allow_auto_approve: false };
  pc.printers[1].local_settings = { allow_auto_approve: false };
  const { view } = await mountApp({ paired: true, pc });

  // The header's chips: a mark, the name and one short word.
  assert.match(textOf(view.find('chip:prn_ender3')), /Ender 3.*42%/);
  assert.match(textOf(view.find('chip:prn_mk4')), /Workshop Mk4.*Ready/);

  // The page: everything the strip showed.
  await openPrinter(view, 'prn_ender3');
  assert.match(textOf(view.find('printer:prn_ender3:state')), /Printing/);
  assert.equal(textOf(view.find('printer:prn_ender3:pct')), '42%');
  assert.match(textOf(view.find('printer:prn_ender3:temp:nozzle')), /Nozzle.*200°.*of 200°/);
  assert.match(textOf(view.find('printer:prn_ender3:temp:bed')), /Bed.*60°.*of 60°/);
  assert.equal(view.find('printer:prn_ender3:temps')?.props.accessibilityLabel, 'Nozzle 200/200 °C · Bed 60/60 °C');
  // Online: no last-seen line.
  assert.equal(view.find('printer:prn_ender3:last-seen'), undefined);
  assert.equal(textOf(view.find('printer:prn_ender3:settings:detail')), 'Always ask me');

  await openPrinter(view, 'prn_mk4');
  assert.match(textOf(view.find('printer:prn_mk4:state')), /Ready/);
  // Both switches: the mode is on, and the PC's tick is off.
  assert.equal(textOf(view.find('printer:prn_mk4:settings:detail')), 'Auto-approve, but off on the PC');
  await view.unmount();

  // The PC goes quiet: when it was last heard from, and what to check.
  const quiet = new FakePc();
  quiet.devices[0].online = false;
  const b = await mountApp({ paired: true, pc: quiet });
  assert.match(textOf(b.view.find('chip:prn_mk4')), /Offline/);
  await openPrinter(b.view, 'prn_mk4');
  assert.equal(textOf(b.view.find('printer:prn_mk4:last-seen')), 'Last seen 2 min ago');
  assert.match(textOf(b.view.find('printer:prn_mk4:hint')), /Refab is running on the PC/);
  await b.view.unmount();
});

test('status_strip_shows_last_seen_and_both_auto_approve_switches: labels', () => {
  assert.equal(approvalLabel('auto_approve', true), 'Auto-approve');
  assert.equal(approvalLabel('auto_approve', false), 'Auto-approve, but off on the PC');
  assert.equal(approvalLabel('always_ask', true), 'Always ask me');
  assert.equal(approvalLabel(null, null), 'Not known yet');
  assert.equal(lastSeenLabel(null, false, NOW_S), 'Never seen');
  assert.equal(lastSeenLabel(NOW_S - 5, true, NOW_S), 'Last seen just now');
  assert.equal(lastSeenLabel(NOW_S - 7200, false, NOW_S), 'Last seen 2 h ago');
  assert.equal(lastSeenLabel(NOW_S - 3 * 86400, false, NOW_S), 'Last seen 3 d ago');
  assert.deepEqual(stateOf({ kind: 'paused', reason: 'runout' }, true), { label: 'Paused: filament ran out', tone: 'attention' });
  assert.deepEqual(stateOf({ kind: 'idle' }, false), { label: 'Offline: the PC is not connected', tone: 'offline' });
});

test('degraded_mode_when_assistant_unavailable: the model is down', async () => {
  const { view, pc } = await mountApp({ paired: true, pc: withAssistant(new FakePc()) });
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
  await openAssistantAdvanced(view);
  assert.ok(view.find('assistant:key:enter'));
  await backToChat(view);
  await view.unmount();
});

test('degraded_mode_when_assistant_unavailable: no API key, and no Assistant on the PC', async () => {
  const a = await mountApp({ paired: true });
  a.pc.push({ type: 'assistant.status', available: false, reason: 'no_api_key' });
  await flush();
  assert.match(textOf(a.view.find('degraded')), /Use Claude on this PC, or add a key/);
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
