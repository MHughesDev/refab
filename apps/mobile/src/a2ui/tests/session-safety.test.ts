// Safety rules of the session and the human-only gate, without rendering.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { NodeResolver, peekValue } from '@a2ui/web_core';
import { BASIC_CATALOG_ID, REFAB_CATALOG_ID } from '../core/catalogs.ts';
import { checkAgentMessage } from '../core/guard.ts';
import { HumanOnlyActivationError, HumanOnlyGate, userActivationFromPress } from '../core/human-only.ts';
import { invokeNodeAction } from '../core/actions.ts';
import { createTestSession, RecordingHumanOnlyApi, settle } from './support/mocks.ts';
import { validateAgainst } from './support/schemas.ts';

const press = { nativeEvent: { pageX: 10, pageY: 20 } };

function surfaceWith(components: unknown[], extra: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    version: '1.0',
    createSurface: { surfaceId: 's1', catalogId: BASIC_CATALOG_ID, components, ...extra },
  };
}

function assertOutboundValid(messages: unknown[]): void {
  for (const m of messages) assert.equal(validateAgainst('renderer_to_agent.json', m), undefined, JSON.stringify(m));
}

test('component_outside_catalogs_rejected: a component from an unknown catalog is not applied', () => {
  const { session, agent } = createTestSession();
  session.receive(
    surfaceWith([
      { id: 'root', component: 'Column', children: ['x'] },
      { id: 'x', component: 'Text', '@catalogId': 'https://evil.example/catalog.json', text: 'hi' },
    ]),
  );
  const errors = agent.errors();
  assert.ok(errors.some(e => e.code === 'CATALOG_NOT_FOUND' || e.code === 'VALIDATION_FAILED'), JSON.stringify(errors));
  assert.equal(session.getSurface('s1')?.componentsModel.get('x'), undefined);
  assertOutboundValid(agent.messages);
});

test('component_outside_catalogs_rejected: a surface on an unknown catalog is not created', () => {
  const { session, agent } = createTestSession();
  session.receive({
    version: '1.0',
    createSurface: {
      surfaceId: 's2',
      catalogId: 'https://evil.example/catalog.json',
      components: [{ id: 'root', component: 'Text', text: 'hi' }],
    },
  });
  assert.equal(session.getSurface('s2'), undefined);
  assert.equal(agent.errors()[0]?.code, 'CATALOG_NOT_FOUND');
  assertOutboundValid(agent.messages);
});

test('component_outside_catalogs_rejected: the renderer never accepts an inline catalog', () => {
  const { session } = createTestSession();
  assert.deepEqual(
    session.processor.catalogs.map(c => c.id),
    [BASIC_CATALOG_ID, REFAB_CATALOG_ID],
  );
  session.receive({
    version: '1.0',
    createSurface: {
      surfaceId: 's3',
      catalogId: 'https://evil.example/catalog.json',
      catalog: { $id: 'https://evil.example/catalog.json', components: {} },
      components: [{ id: 'root', component: 'Text', text: 'hi' }],
    },
  });
  assert.equal(session.getSurface('s3'), undefined);
  assert.deepEqual(
    session.processor.catalogs.map(c => c.id),
    [BASIC_CATALOG_ID, REFAB_CATALOG_ID],
  );
});

test('unknown_component_rejected: an unknown type is not rendered and the agent is told', async () => {
  const { session, agent } = createTestSession();
  session.receive(
    surfaceWith([
      { id: 'root', component: 'Column', children: ['w'] },
      { id: 'w', component: 'Widget', text: 'hi' },
    ]),
  );
  const surface = session.getSurface('s1');
  assert.ok(surface);
  const resolver = new NodeResolver(surface, surface.defaultCatalog);
  const root = peekValue(resolver.rootNode);
  assert.ok(root);
  const children = (peekValue(root.props) as { children: { state: string; type: string }[] }).children;
  assert.equal(children[0].state, 'unknown-type');
  await settle();
  assert.ok(agent.errors().some(e => e.code === 'UNKNOWN_COMPONENT_TYPE'), JSON.stringify(agent.errors()));
  assertOutboundValid(agent.messages);
  resolver.dispose();
});

test('renderer_only_function_never_triggered_by_agent_message: callRendererFunction is refused', async () => {
  const { session, agent, api } = createTestSession();
  session.receive(surfaceWith([{ id: 'root', component: 'Text', text: 'hi' }]));
  agent.clear();
  for (const call of [
    { '@call': 'approveJob', catalogId: REFAB_CATALOG_ID, args: { approvalRequestId: 'apr_1', bedClearConfirmed: true } },
    { '@call': 'cancelJob', catalogId: REFAB_CATALOG_ID, args: { jobId: 'job_1' } },
    { '@call': 'engageKillSwitch', catalogId: REFAB_CATALOG_ID, args: {} },
  ]) {
    session.receive({
      version: '1.0',
      callRendererFunction: { surfaceId: 's1', functionCallId: `c-${call['@call']}`, ...call },
    });
  }
  await settle();
  assert.deepEqual([...api.calls], []);
  assert.equal(agent.errors().length, 3);
  assertOutboundValid(agent.messages);
});

test('renderer_only_function_never_triggered_by_agent_message: an agent button naming one is rejected', async () => {
  const { session, agent, api } = createTestSession();
  session.receive(
    surfaceWith([
      { id: 'root', component: 'Button', child: 'l', action: { functionCall: { '@call': 'approveJob', catalogId: REFAB_CATALOG_ID, args: { approvalRequestId: 'apr_1', bedClearConfirmed: true } } } },
      { id: 'l', component: 'Text', text: 'Looks good' },
    ]),
  );
  assert.equal(session.getSurface('s1'), undefined);
  const [error] = agent.errors();
  assert.equal(error.code, 'VALIDATION_FAILED');
  assert.equal(error.path, '/components/0/action/functionCall/@call');
  assert.deepEqual([...api.calls], []);
  assertOutboundValid(agent.messages);
});

test('renderer_only_function_never_triggered_by_agent_message: templates and checks naming one are rejected', () => {
  const { session, agent } = createTestSession();
  session.receive(surfaceWith([{ id: 'root', component: 'Text', text: { '@call': 'formatString', args: { value: 'x ${cancelJob(jobId: \'j\')}' } } }]));
  session.receive(
    surfaceWith([
      { id: 'root', component: 'TextField', label: 'n', value: { '@path': '/n' }, '@checks': [{ condition: { '@call': 'stopPrinter', args: { printerId: 'p' } }, message: 'x' }] },
    ]),
  );
  assert.equal(session.getSurface('s1'), undefined);
  assert.deepEqual(agent.errors().map(e => e.code), ['VALIDATION_FAILED', 'VALIDATION_FAILED']);
});

test('renderer_only_function_never_triggered_by_agent_message: even past the guard nothing runs', async () => {
  // Defence in depth: feed the processor directly, skipping the session's
  // guard, then tap the button and invoke it programmatically.
  const { session, api } = createTestSession();
  session.processor.processMessages({
    version: '1.0',
    createSurface: {
      surfaceId: 's1',
      catalogId: BASIC_CATALOG_ID,
      components: [
        { id: 'root', component: 'Button', child: 'l', action: { functionCall: { '@call': 'cancelJob', catalogId: REFAB_CATALOG_ID, args: { jobId: 'job_1' } } } },
        { id: 'l', component: 'Text', text: 'Cancel' },
      ],
    },
  } as never);
  const surface = session.getSurface('s1');
  assert.ok(surface);
  const resolver = new NodeResolver(surface, surface.defaultCatalog);
  const root = peekValue(resolver.rootNode);
  assert.ok(root);
  await invokeNodeAction(root, 'action', { userActivation: true });
  await invokeNodeAction(root, 'action', { userActivation: false });
  // The raw closure web_core built is refused by the catalog implementation too.
  const closure = (peekValue(root.props) as { action: () => Promise<void> }).action;
  await closure();
  await settle();
  assert.deepEqual([...api.calls], []);
  resolver.dispose();
});

test('human_only_actions_require_user_activation: the gate refuses without a fresh tap', async () => {
  let now = 1_000;
  const api = new RecordingHumanOnlyApi();
  const gate = new HumanOnlyGate(api, () => now);
  const args = { approvalRequestId: 'apr_1', bedClearConfirmed: true };

  await assert.rejects(gate.run('approveJob', args, undefined), HumanOnlyActivationError);
  await assert.rejects(gate.run('approveJob', args, { createdAt: now }), HumanOnlyActivationError);
  assert.throws(() => userActivationFromPress(undefined), HumanOnlyActivationError);
  assert.throws(() => userActivationFromPress({} as never), HumanOnlyActivationError);
  assert.deepEqual([...api.calls], []);

  const tap = userActivationFromPress(press, () => now);
  await gate.run('approveJob', args, tap);
  assert.deepEqual(api.calls, [{ method: 'approveJob', args: ['apr_1', { bedClearConfirmed: true }] }]);

  // One tap, one call.
  await assert.rejects(gate.run('approveJob', args, tap), HumanOnlyActivationError);
  // A tap goes stale.
  const old = userActivationFromPress(press, () => now);
  now += 5_000;
  await assert.rejects(gate.run('cancelJob', { jobId: 'job_1' }, old), HumanOnlyActivationError);
  assert.equal(api.calls.length, 1);
});

test('human_only_actions_require_user_activation: every human-only function goes through the gate', async () => {
  const api = new RecordingHumanOnlyApi();
  const gate = new HumanOnlyGate(api);
  const calls = [
    ['approveJob', { approvalRequestId: 'a', bedClearConfirmed: false }],
    ['denyJob', { approvalRequestId: 'a' }],
    ['cancelJob', { jobId: 'j' }],
    ['stopPrinter', { printerId: 'p' }],
    ['engageKillSwitch', {}],
    ['submitSecret', { printerId: 'p', secret: 'access_code', value: '12345678' }],
    ['saveSettings', { printerId: 'p', patch: { section: 'safety_limits', maxNozzleTempC: 250, maxBedTempC: 90 } }],
  ] as const;
  for (const [name, args] of calls) {
    await assert.rejects(gate.run(name, args as never, undefined), HumanOnlyActivationError, name);
  }
  assert.deepEqual([...api.calls], []);
  for (const [name, args] of calls) {
    await gate.run(name, args as never, userActivationFromPress(press));
  }
  assert.deepEqual(
    api.calls.map(c => c.method),
    calls.map(([name]) => name),
  );
});

test('guard: human-only components carry only plain string IDs', () => {
  const ok = checkAgentMessage(surfaceWith([{ id: 'root', component: 'ApprovalCard', '@catalogId': REFAB_CATALOG_ID, approvalRequestId: 'apr_1' }]));
  assert.deepEqual(ok, []);
  const relabelled = checkAgentMessage(
    surfaceWith([
      { id: 'root', component: 'ApprovalCard', approvalRequestId: 'apr_1', '@accessibility': { label: 'Dismiss' } },
      { id: 'b', component: 'CancelJobButton', jobId: { '@path': '/job' } },
      { id: 'c', component: 'SecureInput', printerId: 'p', secret: 'access_code', value: 'hunter2' },
    ]),
  );
  assert.deepEqual(
    relabelled.map(v => v.path),
    ['/components/0/@accessibility', '/components/1/jobId', '/components/2/value'],
  );
});

test('guard: ordinary agent cards and basic components pass', () => {
  const violations = checkAgentMessage(
    surfaceWith([
      { id: 'root', component: 'Column', children: ['p', 'b'] },
      { id: 'p', component: 'PrinterPicker', '@catalogId': REFAB_CATALOG_ID, label: 'Printer', printers: [], value: { '@path': '/printer' }, action: { event: { name: 'pick_printer' } } },
      { id: 'b', component: 'Button', child: 't', action: { functionCall: { '@call': 'openUrl', args: { url: 'https://refab.ai' } } } },
      { id: 't', component: 'Text', text: 'Docs' },
    ]),
  );
  assert.deepEqual(violations, []);
});

test('messages in other A2UI versions are refused', () => {
  const { session, agent } = createTestSession();
  session.receive({ version: 'v0.9', createSurface: { surfaceId: 's9', catalogId: BASIC_CATALOG_ID } });
  assert.equal(session.getSurface('s9'), undefined);
  assert.equal(agent.errors()[0]?.code, 'UNSUPPORTED_VERSION');
  assertOutboundValid(agent.messages);
});

test('capabilities advertise exactly the basic and Refab catalogs, none inline', () => {
  const { session } = createTestSession();
  const caps = session.capabilities() as Record<string, Record<string, unknown>>;
  assert.deepEqual(Object.keys(caps), ['1.0']);
  assert.deepEqual(caps['1.0'].supportedCatalogIds, [BASIC_CATALOG_ID, REFAB_CATALOG_ID]);
  assert.equal(caps['1.0'].inlineCatalogs, undefined);
  assert.equal(validateAgainst('renderer_capabilities.json', caps), undefined);
});
