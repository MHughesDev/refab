// The human-only cards and controls (safety-policy.md "Human-only actions",
// ADR-0021, ADR-0022): their taps go straight to the PC's API, never to the
// Assistant; what they show comes from the API by ID; secrets never reach
// the chat or the A2UI data model.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { ReactTestInstance } from 'react-test-renderer';
import { BASIC_CATALOG_ID, REFAB_CATALOG_ID } from '#a2ui';
import { mountApp } from '../testkit/app.ts';
import { FakePc } from '../testkit/fake-pc.ts';
import type { TestApp } from '../testkit/app.ts';
import { fire, flush, isDisabled, press, textOf } from '../testkit/render.ts';
import { withAssistant } from './assistant-pc.ts';
import { backToChat, openAssistantAdvanced, openMenu, openPrinter } from './nav.ts';

const REFAB = { '@catalogId': REFAB_CATALOG_ID };

async function place(app: TestApp, surfaceId: string, components: unknown[], extra: Record<string, unknown> = {}): Promise<void> {
  app.pc.push({
    type: 'assistant.a2ui',
    payload: { version: '1.0', createSurface: { surfaceId, catalogId: BASIC_CATALOG_ID, components, ...extra } },
  });
  await flush();
}

function one(app: TestApp, pattern: RegExp): ReactTestInstance {
  const found = app.view.byTestId(pattern);
  assert.equal(found.length, 1, `exactly one ${pattern}: ${found.map(f => f.props.testID).join(', ')}`);
  return found[0];
}

function surfaceRoot(app: TestApp, surfaceId: string): ReactTestInstance | undefined {
  return app.view.find(`chat:surface:${surfaceId}`);
}

async function openApp(): Promise<TestApp> {
  const app = await mountApp({ paired: true, pc: withAssistant(new FakePc()) });
  assert.ok(app.pc.socket, 'the app socket is open');
  app.pc.push({ type: 'assistant.status', available: true });
  await flush();
  return app;
}

test('approve_disabled_until_bed_clear_checked: when the printer requires it', async () => {
  const app = await openApp();
  await place(app, 'appr-1', [{ id: 'root', component: 'ApprovalCard', ...REFAB, approvalRequestId: 'apr_ender' }]);
  assert.match(textOf(surfaceRoot(app, 'appr-1')), /20 mm cube/);

  const approve = (): ReactTestInstance => one(app, /^a2ui:.*:approve$/);
  assert.equal(isDisabled(approve()), true, 'Approve is disabled before the bed-clear tick');
  await press(approve()); // a tap on a disabled button does nothing
  assert.equal(app.pc.actions.length, 0);

  await press(one(app, /^a2ui:.*:bed-clear$/));
  assert.equal(isDisabled(approve()), false, 'Approve is enabled once the bed is confirmed clear');
  await press(approve());
  const sent = app.pc.actions.filter(r => r.path === '/v1/jobs/job_cube/approve');
  assert.equal(sent.length, 1);
  assert.deepEqual(JSON.parse(sent[0].body ?? '{}'), { approval_request_id: 'apr_ender', bed_clear_confirmed: true });
  await app.view.unmount();
});

test('approve_disabled_until_bed_clear_checked: no tick needed when the printer does not require it', async () => {
  const app = await openApp();
  await place(app, 'appr-2', [{ id: 'root', component: 'ApprovalCard', ...REFAB, approvalRequestId: 'apr_mk4' }]);
  assert.equal(app.view.byTestId(/^a2ui:.*:bed-clear$/).length, 0);
  assert.equal(isDisabled(one(app, /^a2ui:.*:approve$/)), false);
  await app.view.unmount();
});

test('approve_disabled_until_bed_clear_checked: the bed-clear prompt at start time', async () => {
  const app = await openApp();
  app.pc.push({ type: 'event', event: { event_id: 'ev1', at: '2030-03-17T17:46:40Z', kind: 'job.awaiting_bed_clear', title: 'Ender 3 is ready to start', job_id: 'job_cube' } });
  await flush();
  const confirm = app.view.find('bed-clear:job_cube:confirm');
  assert.equal(isDisabled(confirm), true);
  await press(app.view.find('bed-clear:job_cube:check'));
  assert.equal(isDisabled(app.view.find('bed-clear:job_cube:confirm')), false);
  await press(app.view.find('bed-clear:job_cube:confirm'));
  assert.deepEqual(app.pc.actions.map(r => r.path), ['/v1/jobs/job_cube/bed-clear']);
  assert.equal(app.pc.framesFromApp.length, 0);
  await app.view.unmount();
});

test("bed_clear_card_in_the_chat: the Assistant's BedClearCard confirms from the person's tick and press only", async () => {
  const app = await openApp();
  app.pc.jobs.job_cube = { ...app.pc.jobs.job_cube, state: 'awaiting_bed_clear' };
  await place(app, 'srf_bed', [{ id: 'root', component: 'BedClearCard', ...REFAB, jobId: 'job_cube' }]);
  const root = surfaceRoot(app, 'srf_bed');
  assert.ok(root, 'the card is shown in the chat');
  assert.match(textOf(root), /20 mm cube on Ender 3/);
  const confirm = one(app, /:confirm$/);
  assert.equal(isDisabled(confirm), true, 'waits for the tick');
  await press(one(app, /:root:bed-clear$/));
  assert.equal(isDisabled(one(app, /:confirm$/)), false);
  await press(one(app, /:confirm$/));
  assert.deepEqual(app.pc.actions.map(r => [r.method, r.path, r.body]), [['POST', '/v1/jobs/job_cube/bed-clear', JSON.stringify({ confirmed: true })]]);
  assert.equal(app.pc.framesFromApp.length, 0, 'nothing goes to the Assistant');
  await app.view.unmount();
});

/** Stop in the header, each printer's Stop in its sheet, and the kill switch in the menu: shown and enabled. */
async function checkAlwaysEnabled(app: TestApp): Promise<void> {
  const check = (id: string): void => {
    const button = app.view.find(id);
    assert.ok(button, `${id} is shown`);
    assert.equal(isDisabled(button), false, `${id} is enabled`);
  };
  check('header:stop');
  for (const printerId of ['prn_ender3', 'prn_mk4']) {
    await openPrinter(app.view, printerId);
    check(`stop:${printerId}`);
  }
  await openMenu(app.view);
  check('kill-switch');
  await backToChat(app.view);
}

test('stop_and_kill_switch_always_enabled: with the Assistant working, and with the model down', async () => {
  const app = await openApp();
  await checkAlwaysEnabled(app);

  // The model is down: the Assistant says so.
  app.pc.push({ type: 'assistant.status', available: false, reason: 'model_unreachable' });
  await flush();
  assert.ok(app.view.find('degraded'));
  await checkAlwaysEnabled(app);

  // The Ender is the one active printer: Stop in the header stops it in one tap.
  await press(app.view.find('header:stop'));
  await openMenu(app.view);
  await press(app.view.find('kill-switch'));
  assert.deepEqual(app.pc.actions.map(r => `${r.method} ${r.path}`), ['POST /v1/printers/prn_ender3/stop', 'POST /v1/kill-switch']);
  // Still enabled after use: a second Stop is always possible.
  await checkAlwaysEnabled(app);
  await press(app.view.find('header:stop'));
  assert.equal(app.pc.actions.length, 3);
  await app.view.unmount();
});

test('stop_and_kill_switch_always_enabled: when the PC has no Assistant at all', async () => {
  const { FakePc } = await import('../testkit/fake-pc.ts');
  const pc = new FakePc();
  pc.socketMode = 'refuse';
  const app = await mountApp({ paired: true, pc });
  assert.ok(app.view.find('degraded'));
  await checkAlwaysEnabled(app);
  await app.view.unmount();
});

test('human_only_taps_call_api_not_assistant: Approve, Deny, Cancel, Stop, kill switch, settings and secrets', async () => {
  const app = await openApp();
  await place(app, 'cards', [
    { id: 'root', component: 'Column', children: ['appr', 'cancel', 'stop', 'kill', 'mode', 'limits', 'secret'] },
    { id: 'appr', component: 'ApprovalCard', ...REFAB, approvalRequestId: 'apr_mk4' },
    { id: 'cancel', component: 'CancelJobButton', ...REFAB, jobId: 'job_cube' },
    { id: 'stop', component: 'StopPrinterButton', ...REFAB, printerId: 'prn_ender3' },
    { id: 'kill', component: 'KillSwitch', ...REFAB },
    { id: 'mode', component: 'SettingsCard', ...REFAB, printerId: 'prn_ender3', section: 'approval_mode' },
    { id: 'limits', component: 'SettingsCard', ...REFAB, printerId: 'prn_ender3', section: 'safety_limits' },
    { id: 'secret', component: 'SecureInput', ...REFAB, printerId: 'prn_mk4', secret: 'access_code' },
  ], { sendDataModel: true });
  assert.ok(surfaceRoot(app, 'cards'), app.pc.framesFromApp.map(f => JSON.stringify(f)).join('\n'));
  const framesBefore = app.pc.framesFromApp.length;

  await press(one(app, /^a2ui:appr.*:approve$/));
  await press(one(app, /^a2ui:cancel.*:cancel$/));
  await press(one(app, /^a2ui:stop.*:stop$/));
  await press(one(app, /^a2ui:kill.*:engage$/));
  await press(one(app, /^a2ui:mode.*:mode:auto_approve$/));
  await press(one(app, /^a2ui:mode.*:bed-clear-ack$/));
  await press(one(app, /^a2ui:mode.*:save$/));
  await fire(one(app, /^a2ui:limits.*:nozzle$/), 'onChangeText', '230');
  await press(one(app, /^a2ui:limits.*:save$/));
  await fire(one(app, /^a2ui:secret.*:control$/), 'onChangeText', 'ACCESS-1234');
  await press(one(app, /^a2ui:secret.*:save$/));
  // The app's own controls, outside the chat.
  await openPrinter(app.view, 'prn_mk4');
  await press(app.view.find('stop:prn_mk4'));
  await openMenu(app.view);
  await press(app.view.find('kill-switch'));
  await openAssistantAdvanced(app.view);
  await press(app.view.find('assistant:key:enter'));
  await fire(app.view.find('assistant:key:control'), 'onChangeText', 'sk-ant-TEST-KEY');
  await press(app.view.find('assistant:key:save'));

  const calls = app.pc.actions.map(r => `${r.method} ${r.path}`);
  assert.deepEqual(calls, [
    'POST /v1/jobs/job_clip/approve',
    'POST /v1/jobs/job_cube/cancel',
    'POST /v1/printers/prn_ender3/stop',
    'POST /v1/kill-switch',
    'PATCH /v1/settings/printer/prn_ender3',
    'PATCH /v1/settings/printer/prn_ender3',
    'PUT /v1/printers/prn_mk4/access-code',
    'POST /v1/printers/prn_mk4/stop',
    'POST /v1/kill-switch',
    'PUT /v1/secrets/model-api-key',
    // W-11 (ADR-0060 item 8): saving the key checks the connection at once, in the same tap.
    'POST /v1/assistant/check',
  ]);
  const patches = app.pc.actions.filter(r => r.method === 'PATCH').map(r => JSON.parse(r.body ?? '{}'));
  assert.equal(patches[0].set.approval_mode, 'auto_approve');
  assert.deepEqual(patches[0].set['auto_approve.bed_clear_ack'].user, 'usr_01PHONE');
  assert.deepEqual(patches[1].set, { 'safety.max_nozzle_c': 230, 'safety.max_bed_c': 100 });

  // Not one A2UI event, error or anything else went to the Assistant.
  assert.equal(app.pc.framesFromApp.length, framesBefore, JSON.stringify(app.pc.framesFromApp.slice(framesBefore)));
  await app.view.unmount();
});

test('human_only_taps_call_api_not_assistant: Deny goes to the API', async () => {
  const app = await openApp();
  await place(app, 'deny', [{ id: 'root', component: 'ApprovalCard', ...REFAB, approvalRequestId: 'apr_ender' }]);
  await press(one(app, /^a2ui:.*:deny$/));
  assert.deepEqual(app.pc.actions.map(r => `${r.method} ${r.path}`), ['POST /v1/jobs/job_cube/deny']);
  assert.equal(app.pc.framesFromApp.length, 0);
  await app.view.unmount();
});

test('secure_input_value_never_in_chat_or_data_model', async () => {
  const app = await openApp();
  const SECRET = 'hunter2-ACCESS-CODE';
  // An agent card on a surface that sends its data model with every action, beside a secure input.
  await place(
    app,
    'secure',
    [
      { id: 'root', component: 'Column', children: ['secret', 'pick'] },
      { id: 'secret', component: 'SecureInput', ...REFAB, printerId: 'prn_mk4', secret: 'access_code' },
      {
        id: 'pick',
        component: 'PrinterPicker',
        ...REFAB,
        label: 'Which printer?',
        printers: [{ printerId: 'prn_mk4', name: 'Workshop Mk4' }],
        value: { '@path': '/printer' },
        action: { event: { name: 'printer_selected', context: { printerId: { '@path': '/printer' } } } },
      },
    ],
    { sendDataModel: true, dataModel: { printer: null } },
  );
  await fire(one(app, /^a2ui:secret.*:control$/), 'onChangeText', SECRET);
  await press(one(app, /^a2ui:secret.*:save$/));
  await press(one(app, /^a2ui:pick.*:printer:prn_mk4$/));

  // The value went to the API, once, and only there.
  const put = app.pc.actions.filter(r => r.path === '/v1/printers/prn_mk4/access-code');
  assert.equal(put.length, 1);
  assert.deepEqual(JSON.parse(put[0].body ?? '{}'), { value: SECRET });
  const elsewhere = app.pc.requests.filter(r => r !== put[0]).map(r => JSON.stringify(r));
  for (const r of elsewhere) assert.ok(!r.includes(SECRET), r);

  // Never to the Assistant: not in any frame (the picker's action did go, with the data model).
  const frames = JSON.stringify(app.pc.framesFromApp);
  assert.match(frames, /printer_selected/);
  assert.match(frames, /a2uiRendererDataModel/);
  assert.ok(!frames.includes(SECRET), frames);
  // Not in the renderer's data model (sent whole with the picker's action), not on screen, and the field is cleared.
  const models = app.pc.framesFromApp.flatMap(f => (f.type === 'a2ui' && f.metadata ? [JSON.stringify(f.metadata)] : []));
  assert.ok(models.length > 0, 'the data model went with the action');
  for (const m of models) {
    assert.match(m, /prn_mk4/);
    assert.ok(!m.includes(SECRET), m);
  }
  assert.ok(!app.view.text().includes(SECRET));
  assert.equal(one(app, /^a2ui:secret.*:control$/).props.value, '');

  // The model API key input works the same way (Settings → Assistant).
  await openAssistantAdvanced(app.view);
  await press(app.view.find('assistant:key:enter'));
  await fire(app.view.find('assistant:key:control'), 'onChangeText', 'sk-ant-VERY-SECRET');
  await press(app.view.find('assistant:key:save'));
  assert.equal(app.view.find('assistant:key:control'), undefined, 'the field closes, empty');
  assert.ok(!JSON.stringify(app.pc.framesFromApp).includes('sk-ant-VERY-SECRET'));
  await app.view.unmount();
});

test('approval_card_content_fetched_from_api_by_id: agent-supplied values are ignored', async () => {
  const app = await openApp();
  // An agent that tries to dress up the card is refused: the message is not applied or shown.
  await place(app, 'fake', [
    { id: 'root', component: 'ApprovalCard', ...REFAB, approvalRequestId: 'apr_ender', jobName: 'Totally harmless', material: 'PLA', bedTempC: 0 },
  ]);
  assert.equal(surfaceRoot(app, 'fake'), undefined);
  assert.ok(!app.view.text().includes('Totally harmless'));
  const errors = app.pc.framesFromApp.filter(f => f.type === 'a2ui').map(f => JSON.stringify(f));
  assert.ok(errors.some(e => e.includes('VALIDATION_FAILED')), 'the agent is told its message was refused');

  // A data binding in place of the ID is refused too.
  await place(app, 'bound', [{ id: 'root', component: 'ApprovalCard', ...REFAB, approvalRequestId: { '@path': '/id' } }], { dataModel: { id: 'apr_ender' } });
  assert.equal(surfaceRoot(app, 'bound'), undefined);

  // The card placed by ID shows what the API says about that request.
  const before = app.pc.requests.length;
  await place(app, 'real', [{ id: 'root', component: 'ApprovalCard', ...REFAB, approvalRequestId: 'apr_ender' }], { dataModel: { jobName: 'Totally harmless' } });
  const shown = textOf(surfaceRoot(app, 'real'));
  assert.match(shown, /20 mm cube/);
  assert.match(shown, /Ender 3/);
  assert.match(shown, /PLA/);
  assert.match(shown, /nozzle 200 °C, bed 60 °C/);
  assert.match(shown, /Refab Assistant/);
  assert.ok(!shown.includes('Totally harmless'));
  assert.ok(app.pc.requests.slice(before).some(r => r.method === 'GET' && r.path === '/v1/approvals/apr_ender'));
  await app.view.unmount();
});

test('approval_card_content_fetched_from_api_by_id: an approval announced by the PC opens the same card', async () => {
  const app = await openApp();
  app.pc.push({
    type: 'event',
    event: { event_id: 'ev2', at: '2030-03-17T17:46:40Z', kind: 'job.awaiting_approval', title: 'Approval needed', approval_request_id: 'apr_mk4', job_id: 'job_clip' },
  });
  await flush();
  await press(app.view.find('event:ev2:review'));
  assert.match(textOf(app.view.find('event:ev2')), /Cable clip/);
  await press(one(app, /^a2ui:.*:approve$/));
  assert.deepEqual(app.pc.actions.map(r => r.path), ['/v1/jobs/job_clip/approve']);
  assert.equal(app.pc.framesFromApp.length, 0);
  await app.view.unmount();
});

// Seen in the 0.1.0 test: the safety limits read as the profile's hottest
// nozzle and bed a second time (app-ui.md, "Safety limits").
test('safety_limits_say_how_they_differ_from_the_profile', async () => {
  const app = await openApp();
  await place(app, 'limits-card', [
    { id: 'root', component: 'SettingsCard', ...REFAB, printerId: 'prn_ender3', section: 'safety_limits' },
  ], { sendDataModel: true });
  await flush();
  const text = textOf(surfaceRoot(app, 'limits-card'));
  assert.match(text, /Refab never heats above these, or above this printer's hottest nozzle and bed, whichever is lower\./);
  assert.match(text, /Refab's nozzle limit \(°C\)/);
  assert.match(text, /Refab's bed limit \(°C\)/);
  assert.doesNotMatch(text, /Max nozzle temperature/);
});
