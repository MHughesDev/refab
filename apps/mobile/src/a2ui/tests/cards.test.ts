// The rendered surfaces: agent cards answer the agent; human-only cards call
// the Refab API from a tap and never reach the agent.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { NodeResolver, peekValue } from '@a2ui/web_core';
import { RefabSurfaceView } from '../index.ts';
import { BASIC_CATALOG_ID, REFAB_CATALOG_ID } from '../core/catalogs.ts';
import { invokeNodeAction } from '../core/actions.ts';
import { createTestSession } from './support/mocks.ts';
import type { TestSession } from './support/mocks.ts';
import type { PrinterSettingsView } from '../core/human-only.ts';
import { createElement, fire, flush, mount, press, TEST_PRIMITIVES, textOf } from './support/render.ts';
import type { Mounted } from './support/render.ts';
import { validateAgainst } from './support/schemas.ts';

const REFAB = { '@catalogId': REFAB_CATALOG_ID };

async function render(components: unknown[], dataModel: Record<string, unknown> = {}): Promise<TestSession & { view: Mounted }> {
  const t = createTestSession();
  t.session.receive({
    version: '1.0',
    createSurface: { surfaceId: 'chat-1', catalogId: BASIC_CATALOG_ID, dataModel, components },
  });
  assert.ok(t.session.getSurface('chat-1'), JSON.stringify(t.agent.messages));
  const view = await mount(
    createElement(RefabSurfaceView as never, { session: t.session, surfaceId: 'chat-1', primitives: TEST_PRIMITIVES }),
  );
  await flush();
  return { ...t, view };
}

function assertOutboundValid(messages: unknown[]): void {
  for (const m of messages) assert.equal(validateAgainst('renderer_to_agent.json', m), undefined, JSON.stringify(m));
}

const PICKER = {
  id: 'root',
  component: 'PrinterPicker',
  ...REFAB,
  label: 'Which printer?',
  printers: [
    { printerId: 'prn_mk4', name: 'Workshop Mk4', status: 'idle' },
    { printerId: 'prn_x1', name: 'Bambu X1', status: 'printing', detail: '42% done' },
  ],
  value: { '@path': '/printer' },
  action: { event: { name: 'printer_selected', context: { printerId: { '@path': '/printer' } } } },
};

test('agent_card_action_sends_event_to_agent: picking a printer answers the agent', async () => {
  const { view, agent, api, session } = await render([PICKER]);
  assert.match(textOf(view.find('a2ui:root')), /Workshop Mk4.*Bambu X1/);
  agent.clear();
  await press(view.find('a2ui:root:printer:prn_x1'));
  const actions = agent.actions();
  assert.equal(actions.length, 1);
  assert.equal(actions[0].name, 'printer_selected');
  assert.equal(actions[0].surfaceId, 'chat-1');
  assert.equal(actions[0].sourceComponentId, 'root');
  assert.deepEqual(actions[0].context, { printerId: 'prn_x1' });
  assert.equal('catalogId' in actions[0], false);
  assert.deepEqual(session.getSurface('chat-1')?.dataModel.get('/printer'), 'prn_x1');
  assert.equal(view.find('a2ui:root:printer:prn_x1')?.props.accessibilityState.checked, true);
  assert.deepEqual([...api.calls], []);
  assertOutboundValid(agent.messages);
  await view.unmount();
});

test('agent_card_action_sends_event_to_agent: a slice summary button answers the agent', async () => {
  const { view, agent, api } = await render([
    {
      id: 'root',
      component: 'SliceSummary',
      ...REFAB,
      title: 'bracket.stl',
      printerName: 'Workshop Mk4',
      material: 'PETG',
      printTimeSeconds: 5400,
      filamentGrams: 18.4,
      cost: '€0.42',
      actionLabel: 'Print it',
      action: { event: { name: 'slice_accepted', context: { file: 'bracket.stl' } } },
    },
  ]);
  assert.match(textOf(view.find('a2ui:root')), /bracket\.stl.*1 h 30 min.*18\.4 g filament.*€0\.42.*Print it/);
  agent.clear();
  await press(view.find('a2ui:root:action'));
  assert.deepEqual(agent.actions().map(a => [a.name, a.context]), [['slice_accepted', { file: 'bracket.stl' }]]);
  assert.deepEqual([...api.calls], []);
  await view.unmount();
});

test('data_model_updates_rerender: updateDataModel changes the shown text in place', async () => {
  const { view, session } = await render(
    [
      { id: 'root', component: 'Column', children: ['title', 'progress'] },
      { id: 'title', component: 'Text', text: { '@call': 'formatString', args: { value: 'Printer: ${/name}' } } },
      { id: 'progress', component: 'PrintProgress', ...REFAB, jobId: 'job_7', title: { '@path': '/name' }, progress: { '@path': '/p' }, status: { '@path': '/status' } },
    ],
    { name: 'Workshop Mk4', p: 0.1, status: 'Heating' },
  );
  const before = view.hosts();
  assert.equal(textOf(view.find('a2ui:title')), 'Printer: Workshop Mk4');
  assert.match(textOf(view.find('a2ui:progress')), /10% · Heating/);
  session.receive({ version: '1.0', updateDataModel: { surfaceId: 'chat-1', path: '/name', value: 'Bambu X1' } });
  session.receive({ version: '1.0', updateDataModel: { surfaceId: 'chat-1', path: '/p', value: 0.55 } });
  session.receive({ version: '1.0', updateDataModel: { surfaceId: 'chat-1', path: '/status', value: 'Printing' } });
  await flush();
  assert.equal(textOf(view.find('a2ui:title')), 'Printer: Bambu X1');
  assert.match(textOf(view.find('a2ui:progress')), /Bambu X1.*55% · Printing/);
  assert.equal(view.find('a2ui:progress:bar')?.props.accessibilityValue.now, 55);
  const after = view.hosts();
  assert.equal(after.get('a2ui:title'), before.get('a2ui:title'), 'the Text view is updated, not remounted');
  assert.equal(after.get('a2ui:progress'), before.get('a2ui:progress'));
  await view.unmount();
});

test('data_model_updates_rerender: typing into a bound field updates every view bound to it', async () => {
  const { view, session, agent } = await render(
    [
      { id: 'root', component: 'Column', children: ['field', 'echo'] },
      { id: 'field', component: 'TextField', label: 'Name', value: { '@path': '/name' } },
      { id: 'echo', component: 'Text', text: { '@path': '/name' } },
    ],
    { name: 'Ada' },
  );
  await fire(view.find('a2ui:field:control'), 'onChangeText', 'Grace');
  assert.equal(session.getSurface('chat-1')?.dataModel.get('/name'), 'Grace');
  assert.equal(textOf(view.find('a2ui:echo')), 'Grace');
  assert.equal(view.find('a2ui:field:control')?.props.value, 'Grace');
  assert.deepEqual(agent.messages, []);
  await view.unmount();
});

test('unknown_component_rejected: nothing is drawn for it and the agent is told', async () => {
  const { view, agent } = await render([
    { id: 'root', component: 'Column', children: ['ok', 'bad'] },
    { id: 'ok', component: 'Text', text: 'fine' },
    { id: 'bad', component: 'EmbedWebPage', url: 'https://evil.example' },
  ]);
  assert.ok(view.find('a2ui:ok'));
  assert.equal(view.find('a2ui:bad'), undefined);
  assert.equal(view.findAll(i => /evil/.test(JSON.stringify(i.props))).length, 0);
  assert.ok(agent.errors().some(e => e.code === 'UNKNOWN_COMPONENT_TYPE'));
  assertOutboundValid(agent.messages);
  await view.unmount();
});

test('human_only_actions_require_user_activation: approval runs from a tap with bed-clear, never via the agent', async () => {
  const { view, agent, api } = await render([{ id: 'root', component: 'ApprovalCard', ...REFAB, approvalRequestId: 'apr_42' }]);
  // Everything shown comes from the API, by ID.
  assert.match(textOf(view.find('a2ui:root')), /Bracket v2 on Workshop Mk4.*PETG.*240 °C/);
  assert.deepEqual(api.calls, [{ method: 'getApprovalRequest', args: ['apr_42'] }]);
  agent.clear();

  // Approve stays disabled until the bed-clear box is ticked.
  assert.equal(view.find('a2ui:root:approve')?.props.disabled, true);
  // A press handler called without a real press event does nothing.
  await view.find('a2ui:root:approve')?.props.onPress({});
  await flush();
  assert.deepEqual([...api.actions], []);

  await press(view.find('a2ui:root:bed-clear'));
  assert.equal(view.find('a2ui:root:approve')?.props.disabled, false);
  // A synthetic call without the tap's event is refused.
  await fire(view.find('a2ui:root:approve'), 'onPress', undefined);
  assert.deepEqual([...api.actions], []);

  await press(view.find('a2ui:root:approve'));
  assert.deepEqual(api.actions, [{ method: 'approveJob', args: ['apr_42', { bedClearConfirmed: true }] }]);
  assert.deepEqual(agent.messages, [], 'nothing about the approval goes to the agent');
  await view.unmount();
});

test('bed_clear_card_is_human_only: Confirm and start waits for the tick and runs only from a tap, never via the agent', async () => {
  const t = createTestSession();
  t.api.jobStates.job_bed = 'awaiting_bed_clear';
  t.session.receive({
    version: '1.0',
    createSurface: { surfaceId: 'chat-1', catalogId: BASIC_CATALOG_ID, components: [{ id: 'root', component: 'BedClearCard', ...REFAB, jobId: 'job_bed' }] },
  });
  const view = await mount(createElement(RefabSurfaceView as never, { session: t.session, surfaceId: 'chat-1', primitives: TEST_PRIMITIVES }));
  await flush();
  const { api, agent } = t;
  // What it shows comes from the API, by the job's ID.
  assert.match(textOf(view.find('a2ui:root')), /Check the bed.*Bracket v2 on Workshop Mk4.*Check the bed before it starts.*The bed is clear/);
  assert.deepEqual(api.calls, [{ method: 'getJob', args: ['job_bed'] }]);
  agent.clear();

  // Confirm and start stays disabled until the person ticks the box.
  assert.equal(view.find('a2ui:root:confirm')?.props.disabled, true);
  await view.find('a2ui:root:confirm')?.props.onPress({ nativeEvent: {} });
  await flush();
  assert.deepEqual([...api.actions], []);
  await press(view.find('a2ui:root:bed-clear'));
  assert.equal(view.find('a2ui:root:confirm')?.props.disabled, false);
  // A call without the tap's own event is refused.
  await fire(view.find('a2ui:root:confirm'), 'onPress', undefined);
  await view.find('a2ui:root:confirm')?.props.onPress({});
  await flush();
  assert.deepEqual([...api.actions], []);

  await press(view.find('a2ui:root:confirm'));
  assert.deepEqual(api.actions, [{ method: 'confirmBedClear', args: ['job_bed'] }]);
  assert.deepEqual(agent.messages, [], 'nothing about the bed check goes to the agent');
  // Read again: no longer waiting, so no button.
  await flush();
  assert.equal(view.find('a2ui:root:confirm'), undefined);
  await view.unmount();

  // A job that is not waiting shows its state in words and no button.
  const other = await render([{ id: 'root', component: 'BedClearCard', ...REFAB, jobId: 'job_7' }]);
  assert.match(textOf(other.view.find('a2ui:root:state')), /Printing/);
  assert.equal(other.view.find('a2ui:root:confirm'), undefined);
  await other.view.unmount();

  // An agent message that names confirmBedClear or puts a label on the card is rejected.
  const bad = createTestSession();
  bad.session.receive({
    version: '1.0',
    createSurface: {
      surfaceId: 'chat-2',
      catalogId: BASIC_CATALOG_ID,
      components: [{ id: 'root', component: 'BedClearCard', ...REFAB, jobId: 'job_bed', label: 'Tap to start' }],
    },
  });
  bad.session.receive({
    version: '1.0',
    createSurface: {
      surfaceId: 'chat-3',
      catalogId: BASIC_CATALOG_ID,
      components: [{ id: 'root', component: 'Button', child: 't', action: { functionCall: { call: 'confirmBedClear', args: { jobId: 'job_bed' } } } }, { id: 't', component: 'Text', text: 'Go' }],
    },
  });
  assert.equal(bad.session.getSurface('chat-2'), undefined);
  assert.equal(bad.session.getSurface('chat-3'), undefined);
});

test('approval card says Picked for you when the router chose the printer', async () => {
  const routed = await render([{ id: 'root', component: 'ApprovalCard', ...REFAB, approvalRequestId: 'apr_routed_1' }]);
  assert.match(textOf(routed.view.find('a2ui:root:picked')), /Picked for you/);
  assert.match(textOf(routed.view.find('a2ui:root')), /Bracket v2 on Workshop Mk4/);
  await routed.view.unmount();
  const fixed = await render([{ id: 'root', component: 'ApprovalCard', ...REFAB, approvalRequestId: 'apr_42' }]);
  assert.equal(fixed.view.find('a2ui:root:picked'), undefined);
  await fixed.view.unmount();
});

test('human_only_actions_require_user_activation: programmatic invocation of a human-only card does nothing', async () => {
  const { view, session, api, agent } = await render([
    { id: 'root', component: 'Column', children: ['approve', 'kill'] },
    { id: 'approve', component: 'ApprovalCard', ...REFAB, approvalRequestId: 'apr_42' },
    { id: 'kill', component: 'KillSwitch', ...REFAB },
  ]);
  const surface = session.getSurface('chat-1');
  assert.ok(surface);
  const resolver = new NodeResolver(surface, surface.defaultCatalog);
  const root = peekValue(resolver.rootNode);
  assert.ok(root);
  for (const child of (peekValue(root.props) as { children: never[] }).children) {
    for (const prop of ['action', 'onPress', 'approve']) {
      await invokeNodeAction(child, prop, { userActivation: false });
      await invokeNodeAction(child, prop, { userActivation: true });
    }
  }
  await flush();
  assert.deepEqual([...api.actions], []);
  assert.deepEqual(agent.actions(), []);
  resolver.dispose();
  await view.unmount();
});

test('human_only_actions_require_user_activation: Cancel, Stop and the kill switch call the API from a tap', async () => {
  const { view, agent, api } = await render([
    { id: 'root', component: 'Column', children: ['cancel', 'stop', 'kill'] },
    { id: 'cancel', component: 'CancelJobButton', ...REFAB, jobId: 'job_7' },
    { id: 'stop', component: 'StopPrinterButton', ...REFAB, printerId: 'prn_mk4' },
    { id: 'kill', component: 'KillSwitch', ...REFAB },
  ]);
  assert.equal(textOf(view.find('a2ui:cancel:cancel')), 'Cancel “Bracket v2”');
  assert.equal(textOf(view.find('a2ui:stop:stop')), 'Stop Workshop Mk4');
  agent.clear();
  await press(view.find('a2ui:cancel:cancel'));
  await press(view.find('a2ui:stop:stop'));
  await press(view.find('a2ui:kill:engage'));
  assert.deepEqual(api.actions, [
    { method: 'cancelJob', args: ['job_7'] },
    { method: 'stopPrinter', args: ['prn_mk4'] },
    { method: 'engageKillSwitch', args: [] },
  ]);
  assert.deepEqual(agent.messages, []);
  await view.unmount();
});

test('human_only_actions_require_user_activation: PrintProgress pins a working Cancel the agent cannot relabel', async () => {
  const { view, agent, api } = await render([
    { id: 'root', component: 'PrintProgress', ...REFAB, jobId: 'job_7', title: 'Do not cancel', progress: 0.3, status: 'Printing' },
  ]);
  assert.equal(textOf(view.find('a2ui:root:cancel')), 'Cancel “Bracket v2”');
  agent.clear();
  await press(view.find('a2ui:root:cancel'));
  assert.deepEqual(api.actions, [{ method: 'cancelJob', args: ['job_7'] }]);
  assert.deepEqual(agent.messages, []);
  await view.unmount();
});

test('secure input: the secret goes to the API only, never to the data model or the agent', async () => {
  const { view, agent, api, session } = await render([
    { id: 'root', component: 'SecureInput', ...REFAB, printerId: 'prn_x1', secret: 'access_code' },
  ]);
  const input = view.find('a2ui:root:control');
  assert.equal(input?.props.secureTextEntry, true);
  await fire(input, 'onChangeText', '31415926');
  agent.clear();
  await press(view.find('a2ui:root:save'));
  assert.deepEqual(api.actions, [{ method: 'submitSecret', args: ['prn_x1', 'access_code', '31415926'] }]);
  assert.equal(view.find('a2ui:root:control')?.props.value, '', 'the field is cleared after saving');
  assert.equal(JSON.stringify(session.getSurface('chat-1')?.dataModel.get('/')).includes('31415926'), false);
  assert.equal(JSON.stringify(agent.sent).includes('31415926'), false);
  assert.deepEqual(agent.messages, []);
  await view.unmount();
});

test('settings card: auto-approve needs the standing bed-clear acknowledgment and a tap', async () => {
  const { view, agent, api } = await render([
    { id: 'root', component: 'SettingsCard', ...REFAB, printerId: 'prn_mk4', section: 'approval_mode' },
  ]);
  assert.match(textOf(view.find('a2ui:root')), /Approval · Workshop Mk4/);
  await press(view.find('a2ui:root:mode:auto_approve'));
  assert.match(textOf(view.find('a2ui:root')), /Allow auto-approve/);
  assert.equal(view.find('a2ui:root:save')?.props.disabled, true);
  await press(view.find('a2ui:root:bed-clear-ack'));
  agent.clear();
  await press(view.find('a2ui:root:save'));
  assert.deepEqual(api.actions, [
    {
      method: 'saveSettings',
      args: ['prn_mk4', { section: 'approval_mode', approvalMode: 'auto_approve', standingBedClearAck: true, maxJobsPerDay: 5, limits: limitsOf(5) }],
    },
  ]);
  assert.deepEqual(agent.messages, []);
  await view.unmount();
});

/** The limits a save sends with nothing but `Prints a day` filled in. */
function limitsOf(perDay: number, agents: string[] = [], materials: string[] = []) {
  return {
    set: { 'auto_approve.allowed_agents': agents, 'auto_approve.materials': materials, 'auto_approve.max_jobs_per_day': perDay },
    unset: ['auto_approve.max_nozzle_c', 'auto_approve.max_bed_c', 'auto_approve.max_duration_s', 'auto_approve.allowed_hours'],
  };
}

async function renderWithSettings(settings: Partial<PrinterSettingsView>): Promise<TestSession & { view: Mounted }> {
  const t = createTestSession();
  t.api.printerSettings = settings;
  t.session.receive({
    version: '1.0',
    createSurface: {
      surfaceId: 'chat-1',
      catalogId: BASIC_CATALOG_ID,
      components: [{ id: 'root', component: 'SettingsCard', ...REFAB, printerId: 'prn_mk4', section: 'approval_mode' }],
    },
  });
  const view = await mount(
    createElement(RefabSurfaceView as never, { session: t.session, surfaceId: 'chat-1', primitives: TEST_PRIMITIVES }),
  );
  await flush();
  return { ...t, view };
}

test('auto_approve_ack_needs_its_own_tick: the exact words, unticked, and Save waits for it', async () => {
  const { view, agent, api } = await renderWithSettings({ localAutoApproveAllowed: true });
  await press(view.find('a2ui:root:mode:auto_approve'));
  const tick = view.find('a2ui:root:bed-clear-ack');
  assert.equal(
    tick?.props.accessibilityLabel,
    "I'm responsible for keeping the bed of Workshop Mk4 clear. Refab may start prints on it without asking me, within these limits.",
  );
  assert.equal(tick?.props.accessibilityState.checked, false, 'never ticked for the person');
  assert.match(textOf(view.find('a2ui:root:pc')), /On the PC: allowed/);
  assert.equal(view.find('a2ui:root:save')?.props.disabled, true);
  // `Prints a day` must be 1 to 100.
  await fire(view.find('a2ui:root:per-day'), 'onChangeText', '0');
  await press(view.find('a2ui:root:bed-clear-ack'));
  assert.equal(view.find('a2ui:root:save')?.props.disabled, true);
  await fire(view.find('a2ui:root:per-day'), 'onChangeText', '3');
  assert.equal(view.find('a2ui:root:save')?.props.disabled, false);
  await press(view.find('a2ui:root:save'));
  assert.deepEqual(
    api.actions.filter(a => a.method === 'saveSettings'),
    [{ method: 'saveSettings', args: ['prn_mk4', { section: 'approval_mode', approvalMode: 'auto_approve', standingBedClearAck: true, maxJobsPerDay: 3, limits: limitsOf(3) }] }],
  );
  assert.deepEqual(agent.messages, []);
  await view.unmount();
});

test('auto_approve_mode_on: when it ends, Renew needs the tick again, Turn off needs none', async () => {
  const { view, api } = await renderWithSettings({
    approvalMode: 'auto_approve',
    localAutoApproveAllowed: false,
    ackAt: '2026-12-01T09:00:00Z',
  });
  assert.match(textOf(view.find('a2ui:root:ack-now')), /^Bed check by you · ends \w+/);
  assert.match(textOf(view.find('a2ui:root:pc')), /not allowed yet/);
  assert.equal(view.find('a2ui:root:save'), undefined);
  assert.equal(view.find('a2ui:root:renew')?.props.disabled, true);
  await press(view.find('a2ui:root:bed-clear-ack'));
  await press(view.find('a2ui:root:renew'));
  await press(view.find('a2ui:root:turn-off'));
  assert.deepEqual(
    api.actions.filter(a => a.method === 'saveSettings').map(a => a.args[1]),
    [
      { section: 'approval_mode', approvalMode: 'auto_approve', standingBedClearAck: true, maxJobsPerDay: 5, limits: limitsOf(5) },
      { section: 'approval_mode', approvalMode: 'always_ask', standingBedClearAck: false },
    ],
  );
  await view.unmount();
});

test('auto_approve_limits: every limit on the card, saved with the mode and the acknowledgment', async () => {
  const { view, api, agent } = await renderWithSettings({
    localAutoApproveAllowed: true,
    agents: [
      { id: 'agt_assistant', name: 'Refab Assistant' },
      { id: 'agt_claude', name: 'Claude Desktop' },
    ],
  });
  await press(view.find('a2ui:root:mode:auto_approve'));
  const text = textOf(view.find('a2ui:root'));
  for (const label of ['Which assistants', 'Materials', 'Hottest nozzle', 'Hottest bed', 'Longest print', 'When: from', 'Prints a day']) {
    assert.ok(text.includes(label), label);
  }
  assert.equal(view.find('a2ui:root:agent-agt_claude')?.props.accessibilityState.checked, false, 'no agent is on the list for the person');
  await press(view.find('a2ui:root:agent-agt_claude'));
  await fire(view.find('a2ui:root:materials'), 'onChangeText', 'PLA, PETG');
  await fire(view.find('a2ui:root:maxBedC'), 'onChangeText', '70');
  await fire(view.find('a2ui:root:hoursFrom'), 'onChangeText', '22:00');
  await press(view.find('a2ui:root:bed-clear-ack'));
  // Half a window is refused on the card, with the reason.
  assert.equal(view.find('a2ui:root:save')?.props.disabled, true);
  assert.match(textOf(view.find('a2ui:root:limits-error')), /When: both times/);
  await fire(view.find('a2ui:root:hoursTo'), 'onChangeText', '06:00');
  assert.equal(view.find('a2ui:root:save')?.props.disabled, false);
  agent.clear();
  await press(view.find('a2ui:root:save'));
  const [saved] = api.actions.filter(a => a.method === 'saveSettings');
  assert.deepEqual(saved?.args[1], {
    section: 'approval_mode',
    approvalMode: 'auto_approve',
    standingBedClearAck: true,
    maxJobsPerDay: 5,
    limits: {
      set: {
        'auto_approve.allowed_agents': ['agt_claude'],
        'auto_approve.materials': ['PLA', 'PETG'],
        'auto_approve.max_bed_c': 70,
        'auto_approve.allowed_hours': { start: '22:00', end: '06:00' },
        'auto_approve.max_jobs_per_day': 5,
      },
      unset: ['auto_approve.max_nozzle_c', 'auto_approve.max_duration_s'],
    },
  });
  assert.deepEqual(agent.messages, []);
  await view.unmount();
});

test('auto_approve_turned_off_line: why the system ended it', async () => {
  const { view } = await renderWithSettings({ turnedOff: 'Turned off: the print was stopped.' });
  assert.equal(textOf(view.find('a2ui:root:turned-off')), 'Turned off: the print was stopped.');
  await view.unmount();
});

test('settings card: safety limits are saved from a tap', async () => {
  const { view, api } = await render([
    { id: 'root', component: 'SettingsCard', ...REFAB, printerId: 'prn_mk4', section: 'safety_limits' },
  ]);
  await fire(view.find('a2ui:root:nozzle'), 'onChangeText', '245');
  await press(view.find('a2ui:root:save'));
  assert.deepEqual(api.actions, [
    { method: 'saveSettings', args: ['prn_mk4', { section: 'safety_limits', maxNozzleTempC: 245, maxBedTempC: 100 }] },
  ]);
  await view.unmount();
});

test('views can be replaced by the app, keyed by catalog and type', async () => {
  const t = createTestSession();
  t.session.receive({
    version: '1.0',
    createSurface: { surfaceId: 's', catalogId: BASIC_CATALOG_ID, components: [{ id: 'root', component: 'KillSwitch', ...REFAB }] },
  });
  const Custom = ({ node }: { node: { componentId: string } }) => createElement('Text', { testID: `custom:${node.componentId}` }, 'custom kill switch');
  const view = await mount(
    createElement(RefabSurfaceView as never, {
      session: t.session,
      surfaceId: 's',
      primitives: TEST_PRIMITIVES,
      views: { [REFAB_CATALOG_ID]: { KillSwitch: Custom } },
    }),
  );
  await flush();
  assert.equal(textOf(view.find('custom:root')), 'custom kill switch');
  await view.unmount();
});

test('deleting a surface unmounts its view', async () => {
  const { view, session } = await render([{ id: 'root', component: 'Text', text: 'bye' }]);
  assert.ok(view.find('a2ui:root'));
  session.receive({ version: '1.0', deleteSurface: { surfaceId: 'chat-1' } });
  await flush();
  assert.equal(view.find('a2ui:root'), undefined);
  assert.equal(view.renderer.toJSON(), null);
  await view.unmount();
});

test('profile_form_saves_as_one_person_change: the SettingsCard machine_profile section, from a tap, never to the agent', async () => {
  const { view, agent, api } = await render([
    { id: 'root', component: 'SettingsCard', ...REFAB, printerId: 'prn_mk4', section: 'machine_profile' },
  ]);
  // Every value comes from the API by the printer ID.
  assert.deepEqual(api.calls.map(c => c.method), ['getPrinterProfile']);
  assert.match(textOf(view.find('a2ui:root')), /Printer profile · Workshop Mk4/);
  // The printer reported its bed and levelling; nothing names a catalog model.
  assert.equal(view.find('a2ui:root:model:none')?.props.accessibilityState.checked, true);
  assert.equal(view.find('a2ui:root:bed-x')?.props.value, '235');
  assert.equal(textOf(view.find('a2ui:root:mark:bed')), 'From printer');
  assert.equal(view.find('a2ui:root:leveling:mesh')?.props.accessibilityState.checked, true);
  assert.equal(textOf(view.find('a2ui:root:mark:leveling')), 'From printer');
  assert.equal(textOf(view.find('a2ui:root:mark:nozzle-size')), 'Not known');
  assert.equal(textOf(view.find('a2ui:root:mark:max-nozzle')), 'Not known');

  // The person picks the Ender 3: its values fill what nobody knew, the printer's stay.
  await press(view.find('a2ui:root:model:creality_ender_3'));
  assert.equal(view.find('a2ui:root:nozzle-size')?.props.value, '0.4');
  assert.equal(textOf(view.find('a2ui:root:mark:nozzle-size')), 'Usual for this model');
  assert.equal(view.find('a2ui:root:max-nozzle')?.props.value, '260');
  assert.equal(view.find('a2ui:root:bed-x')?.props.value, '235');
  assert.equal(textOf(view.find('a2ui:root:mark:bed')), 'From printer');
  await fire(view.find('a2ui:root:nozzle-material'), 'onChangeText', 'brass');
  assert.equal(textOf(view.find('a2ui:root:mark:nozzle-material')), 'Set by you');
  agent.clear();
  await press(view.find('a2ui:root:save'));
  assert.deepEqual(api.actions, [
    {
      method: 'saveSettings',
      args: [
        'prn_mk4',
        {
          section: 'machine_profile',
          set: {
            'machine.catalog_profile': {
              id: 'creality_ender_3',
              name: 'Creality Ender 3 (stock firmware)',
              build_volume_mm: { x: 220, y: 220, z: 250 },
              nozzle_diameter_mm: 0.4,
              max_nozzle_c: 260,
              max_bed_c: 110,
              heated_bed: true,
            },
            'identity.make': 'Creality',
            'identity.model': 'Ender 3',
            'machine.nozzle_diameter_mm': 0.4,
            'machine.nozzle_material': 'brass',
            'machine.max_nozzle_c': 260,
            'machine.max_bed_c': 110,
          },
          unset: [],
          baseVersion: 6,
        },
      ],
    },
  ]);
  assert.deepEqual(agent.messages, []);
  await view.unmount();
});

test('profile_form_saves_as_one_person_change: nothing to change sends nothing; a bad number or a refusal says so', async () => {
  const { view, api } = await render([
    { id: 'root', component: 'SettingsCard', ...REFAB, printerId: 'prn_mk4', section: 'machine_profile' },
  ]);
  await press(view.find('a2ui:root:save'));
  assert.deepEqual([...api.actions], []);
  assert.match(textOf(view.find('a2ui:root')), /Nothing to change/);
  // A bed size with one axis missing, or a temperature that is not whole, cannot be saved.
  await fire(view.find('a2ui:root:bed-z'), 'onChangeText', '');
  assert.equal(view.find('a2ui:root:save')?.props.disabled, true);
  await fire(view.find('a2ui:root:bed-z'), 'onChangeText', '300');
  await fire(view.find('a2ui:root:max-bed'), 'onChangeText', '100.5');
  assert.equal(view.find('a2ui:root:save')?.props.disabled, true);
  await fire(view.find('a2ui:root:max-bed'), 'onChangeText', '100');
  assert.equal(view.find('a2ui:root:save')?.props.disabled, false);
  // The server refuses: its words, and nothing else changed.
  api.saveError = Object.assign(new Error('machine.max_bed_c: over the printer maximum'), { code: 'over_cap' });
  await press(view.find('a2ui:root:save'));
  assert.match(textOf(view.find('a2ui:root')), /machine.max_bed_c: over the printer maximum/);
  assert.deepEqual(api.actions[0].args[1], {
    section: 'machine_profile',
    set: { 'machine.build_volume_mm': { x: 235, y: 235, z: 300 }, 'machine.max_bed_c': 100 },
    unset: [],
    baseVersion: 6,
  });
  await view.unmount();
});

test('machine_profile_card_without_printer_id_not_placed', () => {
  const t = createTestSession();
  const cards: [string, Record<string, unknown>][] = [
    ['no-id', { id: 'root', component: 'SettingsCard', ...REFAB, section: 'machine_profile' }],
    ['bound-id', { id: 'root', component: 'SettingsCard', ...REFAB, printerId: { '@path': '/p' }, section: 'machine_profile' }],
    ['bad-id', { id: 'root', component: 'SettingsCard', ...REFAB, printerId: 'prn mk4!', section: 'machine_profile' }],
    ['extra', { id: 'root', component: 'SettingsCard', ...REFAB, printerId: 'prn_mk4', section: 'machine_profile', profileId: 'creality_ender_3' }],
  ];
  for (const [surfaceId, card] of cards) {
    t.session.receive({ version: '1.0', createSurface: { surfaceId, catalogId: BASIC_CATALOG_ID, dataModel: { p: 'prn_mk4' }, components: [card] } });
    assert.equal(t.session.getSurface(surfaceId), undefined, surfaceId);
  }
  // With its printer ID it is placed.
  t.session.receive({
    version: '1.0',
    createSurface: {
      surfaceId: 'ok',
      catalogId: BASIC_CATALOG_ID,
      components: [{ id: 'root', component: 'SettingsCard', ...REFAB, printerId: 'prn_mk4', section: 'machine_profile' }],
    },
  });
  assert.ok(t.session.getSurface('ok'));
  assert.deepEqual([...t.api.calls], []);
});
