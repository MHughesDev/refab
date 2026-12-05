// The Assistant's settings in the chat (M1-32; app-socket.md "Settings",
// "Proposals", "Cards"; ADR-0038): the SettingsCard section `assistant`
// (Settings → Assistant as a card, no ID), a proposal of `assistant.*` keys
// saved with `PATCH /v1/assistant/settings` and its `proposal_id`, and
// Check connection (`checkAssistantConnection`), which runs only from the
// person's own press and never from an agent message.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Proposal } from '@refab/client/api/logbook';
import { RefabSurfaceView } from '../index.ts';
import { BASIC_CATALOG_ID, REFAB_CATALOG_ID } from '../core/catalogs.ts';
import { HUMAN_ONLY_FUNCTIONS, REFAB_CATALOG_DOCUMENT } from '../catalogs/refab-catalog.ts';
import { HumanOnlyActivationError } from '../core/human-only.ts';
import { createTestSession, settle } from './support/mocks.ts';
import type { TestSession } from './support/mocks.ts';
import { createElement, fire, flush, mount, press, TEST_PRIMITIVES, textOf } from './support/render.ts';
import type { Mounted } from './support/render.ts';

const REFAB = { '@catalogId': REFAB_CATALOG_ID };

class CodedError extends Error {
  readonly code: string;
  constructor(code: string, message: string) {
    super(message);
    this.code = code;
  }
}

async function render(card: Record<string, unknown>, setup: (t: TestSession) => void = () => {}): Promise<TestSession & { view: Mounted }> {
  const t = createTestSession();
  setup(t);
  t.session.receive({
    version: '1.0',
    createSurface: { surfaceId: 'chat-1', catalogId: BASIC_CATALOG_ID, components: [{ id: 'root', component: 'SettingsCard', ...REFAB, ...card }] },
  });
  assert.ok(t.session.getSurface('chat-1'), JSON.stringify(t.agent.messages));
  const view = await mount(createElement(RefabSurfaceView as never, { session: t.session, surfaceId: 'chat-1', primitives: TEST_PRIMITIVES }));
  await flush();
  return { ...t, view };
}

function assistantProposal(over: Partial<Proposal> = {}): Proposal {
  return {
    proposal_id: 'spr_a1',
    scope: 'install',
    id: 'install',
    base_version: 4,
    items: [
      { key: 'assistant.provider', now: 'anthropic', proposed: 'openai_compatible', class: 'safety' },
      { key: 'assistant.base_url', now: null, proposed: 'http://127.0.0.1:11434/v1', class: 'safety' },
      { key: 'assistant.model', now: 'claude-sonnet-5-5', proposed: 'llama3.1:8b', class: 'safety' },
    ],
    reason: 'You asked to use the model on this PC.',
    by: { kind: 'agent', id: 'agt_01ASSISTANT', name: 'Assistant' },
    state: 'waiting',
    created_at: 1_900_000_000,
    closed_at: null,
    ...over,
  };
}

test('check_connection_only_from_a_press', async () => {
  // The catalog declares it renderer-only, with user activation.
  assert.ok(HUMAN_ONLY_FUNCTIONS.has('checkAssistantConnection'));
  const fn = (REFAB_CATALOG_DOCUMENT.functions as Record<string, Record<string, unknown>>).checkAssistantConnection;
  assert.equal(fn.allowedCallers, 'rendererOnly');
  assert.equal(fn.requiresUserActivation, true);

  // An agent message naming it is refused, and nothing runs.
  const t = createTestSession();
  t.session.receive({
    version: '1.0',
    createSurface: {
      surfaceId: 's1',
      catalogId: BASIC_CATALOG_ID,
      components: [
        { id: 'root', component: 'Button', child: 'l', action: { functionCall: { '@call': 'checkAssistantConnection', catalogId: REFAB_CATALOG_ID, args: {} } } },
        { id: 'l', component: 'Text', text: 'Check' },
      ],
    },
  });
  assert.equal(t.session.getSurface('s1'), undefined);
  t.session.receive({ version: '1.0', callRendererFunction: { surfaceId: 's1', functionCallId: 'c1', '@call': 'checkAssistantConnection', catalogId: REFAB_CATALOG_ID, args: {} } });
  await settle();
  assert.deepEqual([...t.api.calls], []);

  // The card: reading it checks nothing.
  const { view, api, agent, session } = await render({ section: 'assistant' });
  assert.deepEqual(api.calls.map(c => c.method), ['getAssistant']);
  assert.deepEqual([...api.actions], []);
  // The gate without a tap, and the button's handler without a tap's event, run nothing.
  await assert.rejects(session.humanOnly!.run('checkAssistantConnection', {}, undefined), HumanOnlyActivationError);
  await fire(view.find('a2ui:root:check-connection'), 'onPress', undefined);
  assert.deepEqual([...api.actions], []);
  assert.match(textOf(view.find('a2ui:root')), /Tap the button/);
  // The person's press: one check, its outcome in place, nothing to the agent.
  await press(view.find('a2ui:root:check-connection'));
  assert.deepEqual(api.actions.map(c => c.method), ['checkAssistantConnection']);
  assert.match(textOf(view.find('a2ui:root:check')), /^Works\. Works\. The model can use Refab's tools\.$/);
  // A check that does not run says why.
  api.assistant!.checkError = new CodedError('check_running', 'a check is already running');
  await press(view.find('a2ui:root:check-connection'));
  assert.equal(textOf(view.find('a2ui:root:check')), 'A check is already running.');
  assert.deepEqual(agent.messages, []);
  await view.unmount();
});

test('assistant section: placed with no ID; the form reads GET /v1/assistant and shows no key', async () => {
  const t = createTestSession();
  for (const [surfaceId, card] of [
    ['with-printer', { section: 'assistant', printerId: 'prn_mk4' }],
    ['with-proposal', { section: 'assistant', proposalId: 'spr_1' }],
    ['with-label', { section: 'assistant', label: 'Use my server' }],
  ] as const) {
    t.session.receive({ version: '1.0', createSurface: { surfaceId, catalogId: BASIC_CATALOG_ID, components: [{ id: 'root', component: 'SettingsCard', ...REFAB, ...card }] } });
    assert.equal(t.session.getSurface(surfaceId), undefined, surfaceId);
  }
  const { view, api } = await render({ section: 'assistant' });
  const text = textOf(view.find('a2ui:root'));
  assert.match(text, /Anthropic/);
  assert.match(text, /Key: Set/);
  assert.match(text, /1\.2 M of 5 M tokens this month/);
  assert.equal(view.find('a2ui:root:model')?.props.value, 'claude-sonnet-5-5');
  // No key field: `Enter in Settings` opens Settings → Assistant and sends nothing.
  assert.equal(view.find('a2ui:root:api-key'), undefined);
  await press(view.find('a2ui:root:enter-key'));
  assert.equal(api.assistant!.opened.length, 1);
  assert.deepEqual([...api.actions], []);
  // Save is offered only once something changed.
  assert.equal(view.find('a2ui:root:save'), undefined);
  await view.unmount();

  // A host without the Assistant's settings says so.
  const none = await render({ section: 'assistant' }, s => {
    s.api.assistant = undefined;
  });
  assert.match(textOf(none.view.find('a2ui:root')), /not available here/);
  await none.view.unmount();
});

test('assistant section: Save sends only the changes, then checks the connection from the same tap', async () => {
  const { view, api, agent } = await render({ section: 'assistant' });
  await press(view.find('a2ui:root:provider:openai_compatible'));
  await fire(view.find('a2ui:root:address'), 'onChangeText', 'http://127.0.0.1:11434/v1');
  await fire(view.find('a2ui:root:model'), 'onChangeText', 'llama3.1:8b');
  // Choosing and typing send nothing.
  assert.deepEqual([...api.actions], []);
  await press(view.find('a2ui:root:save'));
  assert.deepEqual(api.actions, [
    { method: 'changeAssistantSettings', args: [{ base_version: 4, provider: 'openai_compatible', base_url: 'http://127.0.0.1:11434/v1', model: 'llama3.1:8b' }] },
    { method: 'checkAssistantConnection', args: [] },
  ]);
  assert.match(textOf(view.find('a2ui:root:check')), /^Works/);
  assert.equal(textOf(view.find('a2ui:root:saved')), 'Saved.');
  // A change of the limit only: no check.
  api.calls.length = 0;
  await fire(view.find('a2ui:root:cap'), 'onChangeText', '6000000');
  await press(view.find('a2ui:root:save'));
  assert.deepEqual(api.actions.map(c => c.method), ['changeAssistantSettings']);
  assert.deepEqual(agent.messages, []);
  await view.unmount();
});

test('assistant proposal: Save goes to PATCH /v1/assistant/settings with the proposal ID and checks after', async () => {
  const { view, api, agent } = await render({ section: 'proposal', proposalId: 'spr_a1' }, t => {
    t.api.proposals.spr_a1 = assistantProposal();
  });
  assert.match(textOf(view.find('a2ui:root:item:0')), /Model provider.*Safety.*NowAnthropic/);
  assert.equal(view.find('a2ui:root:item:0:choice:openai_compatible')?.props.accessibilityState.checked, true);
  assert.equal(view.find('a2ui:root:item:2:input')?.props.value, 'llama3.1:8b');
  await fire(view.find('a2ui:root:item:2:input'), 'onChangeText', 'qwen2.5:7b');
  await press(view.find('a2ui:root:save'));
  assert.deepEqual(api.actions, [
    {
      method: 'changeAssistantSettings',
      args: [{ base_version: 4, proposal_id: 'spr_a1', provider: 'openai_compatible', base_url: 'http://127.0.0.1:11434/v1', model: 'qwen2.5:7b' }],
    },
    { method: 'checkAssistantConnection', args: [] },
  ]);
  // Never the install layer's route.
  assert.ok(!api.calls.some(c => c.method === 'saveSettings'));
  assert.match(textOf(view.find('a2ui:root:check')), /^Works/);
  assert.deepEqual(agent.messages, []);
  await view.unmount();
});

test('assistant proposal: a version conflict shows the values now from GET /v1/assistant', async () => {
  const { view, api } = await render({ section: 'proposal', proposalId: 'spr_a1' }, t => {
    t.api.proposals.spr_a1 = assistantProposal({ items: [{ key: 'assistant.retention_days', now: 365, proposed: 30, class: 'safety' }] });
    t.api.assistant!.changeError = new CodedError('version_conflict', 'The settings changed.');
    t.api.assistant!.doc.settings.retention_days = 90;
    t.api.assistant!.doc.settings.version = 6;
  });
  await press(view.find('a2ui:root:save'));
  assert.equal(textOf(view.find('a2ui:root:item:0:now')), '90 days');
  assert.match(textOf(view.find('a2ui:root')), /changed since/);
  await press(view.find('a2ui:root:save'));
  const saves = api.actions.filter(c => c.method === 'changeAssistantSettings');
  assert.equal(saves.length, 2);
  assert.deepEqual(saves[1].args[0], { base_version: 6, proposal_id: 'spr_a1', retention_days: 30 });
  // The limit only: no check after it.
  assert.ok(!api.actions.some(c => c.method === 'checkAssistantConnection'));
  await view.unmount();
});
