// The SettingsCard `proposal` section (app-socket.md, "Proposals";
// ADR-0037): a change an agent prepared, read from the API by its proposal
// ID, shown as now and proposed with the agent's reason, and saved only by
// the person's own tap, as one change with the proposal's ID.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { NodeResolver, peekValue } from '@a2ui/web_core';
import type { Proposal } from '@refab/client/api/logbook';
import { RefabSurfaceView } from '../index.ts';
import { BASIC_CATALOG_ID, REFAB_CATALOG_ID } from '../core/catalogs.ts';
import { invokeNodeAction } from '../core/actions.ts';
import { HumanOnlyActivationError } from '../core/human-only.ts';
import { createTestSession } from './support/mocks.ts';
import type { TestSession } from './support/mocks.ts';
import { createElement, fire, flush, mount, press, TEST_PRIMITIVES, textOf } from './support/render.ts';
import type { Mounted } from './support/render.ts';

const REFAB = { '@catalogId': REFAB_CATALOG_ID };

function proposal(over: Partial<Proposal> = {}): Proposal {
  return {
    proposal_id: 'spr_1',
    scope: 'printer',
    id: 'prn_mk4',
    base_version: 7,
    items: [
      { key: 'machine.nozzle_diameter_mm', now: 0.4, proposed: 0.6, class: 'setup' },
      { key: 'safety.max_nozzle_c', now: 260, proposed: 280, class: 'safety' },
    ],
    reason: 'You said you fitted a 0.6 hardened nozzle; it is rated to 300 °C.',
    by: { kind: 'agent', id: 'agt_01ASSISTANT', name: 'Assistant' },
    state: 'waiting',
    created_at: 1_900_000_000,
    closed_at: null,
    ...over,
  };
}

async function render(card: Record<string, unknown>, proposals: Proposal[]): Promise<TestSession & { view: Mounted }> {
  const t = createTestSession();
  for (const p of proposals) t.api.proposals[p.proposal_id] = p;
  t.session.receive({
    version: '1.0',
    createSurface: { surfaceId: 'chat-1', catalogId: BASIC_CATALOG_ID, components: [{ id: 'root', component: 'SettingsCard', ...REFAB, ...card }] },
  });
  assert.ok(t.session.getSurface('chat-1'), JSON.stringify(t.agent.messages));
  const view = await mount(createElement(RefabSurfaceView as never, { session: t.session, surfaceId: 'chat-1', primitives: TEST_PRIMITIVES }));
  await flush();
  return { ...t, view };
}

class ConflictError extends Error {
  readonly code = 'version_conflict';
  readonly status = 409;
}

test('proposal_card_shows_now_and_proposed_and_saves_only_on_tap', async () => {
  const { view, api, agent, session } = await render({ section: 'proposal', proposalId: 'spr_1', printerId: 'prn_mk4' }, [proposal()]);
  // Read from the API by the proposal ID, never from the agent's message.
  assert.deepEqual(api.calls.map(c => c.method), ['getProposal']);
  assert.deepEqual(api.calls[0].args, ['spr_1']);
  const text = textOf(view.find('a2ui:root'));
  assert.match(text, /Suggested change · Workshop Mk4/);
  assert.match(text, /Suggested by the Assistant/);
  // Each key in plain words, now and proposed side by side, a Safety mark on the safety key.
  assert.match(textOf(view.find('a2ui:root:item:0')), /Nozzle.*Now0\.4 mm.*Proposed/);
  assert.equal(view.find('a2ui:root:item:0:input')?.props.value, '0.6');
  assert.equal(view.find('a2ui:root:item:0:safety'), undefined);
  assert.match(textOf(view.find('a2ui:root:item:1')), /Hottest nozzle allowed.*Safety.*Now260°/);
  assert.equal(view.find('a2ui:root:item:1:input')?.props.value, '280');
  // The reason, labelled as the Assistant's words.
  assert.equal(textOf(view.find('a2ui:root:reason')), 'The Assistant: “You said you fitted a 0.6 hardened nozzle; it is rated to 300 °C.”');
  // Nothing saved by showing it.
  assert.deepEqual([...api.actions], []);

  // No code path saves without the button's own press: invoking the card's
  // props programmatically, or running the gate without a tap, does nothing.
  const surface = session.getSurface('chat-1');
  assert.ok(surface);
  const resolver = new NodeResolver(surface, surface.defaultCatalog);
  const root = peekValue(resolver.rootNode);
  assert.ok(root);
  for (const prop of ['action', 'onPress', 'save']) {
    await invokeNodeAction(root, prop, { userActivation: false });
    await invokeNodeAction(root, prop, { userActivation: true });
  }
  resolver.dispose();
  await assert.rejects(
    session.humanOnly!.run('saveSettings', { printerId: 'prn_mk4', patch: { section: 'proposal', proposalId: 'spr_1', scope: 'printer', baseVersion: 7, set: {}, unset: [], standingBedClearAck: false } }, undefined),
    HumanOnlyActivationError,
  );
  // A press handler called without a tap's event saves nothing.
  await fire(view.find('a2ui:root:save'), 'onPress', undefined);
  assert.deepEqual([...api.actions], []);
  assert.match(textOf(view.find('a2ui:root')), /Tap the button/);

  // The person changes a value first, then taps Save: one change by the person with the proposal's ID and version.
  await fire(view.find('a2ui:root:item:1:input'), 'onChangeText', '270');
  agent.clear();
  await press(view.find('a2ui:root:save'));
  assert.deepEqual(api.actions, [
    {
      method: 'saveSettings',
      args: [
        'prn_mk4',
        {
          section: 'proposal',
          proposalId: 'spr_1',
          scope: 'printer',
          baseVersion: 7,
          set: { 'machine.nozzle_diameter_mm': 0.6, 'safety.max_nozzle_c': 270 },
          unset: [],
          standingBedClearAck: false,
        },
      ],
    },
  ]);
  // The card shows the outcome, with no buttons; nothing went to the agent.
  assert.equal(textOf(view.find('a2ui:root:outcome')), 'Saved');
  assert.equal(view.find('a2ui:root:save'), undefined);
  assert.equal(view.find('a2ui:root:dismiss'), undefined);
  assert.deepEqual(agent.messages, []);
  await view.unmount();
});

test('proposal card: Not now dismisses from a tap; a closed proposal shows its outcome only', async () => {
  const { view, api, agent } = await render({ section: 'proposal', proposalId: 'spr_1', printerId: 'prn_mk4' }, [proposal()]);
  await press(view.find('a2ui:root:dismiss'));
  assert.deepEqual(api.actions, [{ method: 'dismissProposal', args: ['spr_1'] }]);
  assert.equal(textOf(view.find('a2ui:root:outcome')), 'Not now');
  assert.deepEqual(agent.messages, []);
  await view.unmount();

  for (const [state, words] of [
    ['superseded', 'Replaced by a newer one'],
    ['expired', 'Expired'],
  ] as const) {
    const t = await render({ section: 'proposal', proposalId: 'spr_2' }, [proposal({ proposal_id: 'spr_2', scope: 'install', id: 'install', state })]);
    assert.equal(textOf(t.view.find('a2ui:root:outcome')), words);
    assert.equal(t.view.find('a2ui:root:save'), undefined);
    assert.equal(t.view.find('a2ui:root:item:0:input'), undefined, 'no editable field once closed');
    await t.view.unmount();
  }
});

test('proposal card: turning on auto-approve asks for the acknowledgment, unticked, before Save', async () => {
  const { view, api } = await render({ section: 'proposal', proposalId: 'spr_3', printerId: 'prn_mk4' }, [
    proposal({ proposal_id: 'spr_3', items: [{ key: 'approval_mode', now: 'always_ask', proposed: 'auto_approve', class: 'safety' }] }),
  ]);
  assert.equal(view.find('a2ui:root:item:0:choice:auto_approve')?.props.accessibilityState.checked, true);
  assert.equal(view.find('a2ui:root:bed-clear-ack')?.props.accessibilityState.checked, false);
  assert.equal(view.find('a2ui:root:save')?.props.disabled, true);
  await press(view.find('a2ui:root:bed-clear-ack'));
  await press(view.find('a2ui:root:save'));
  assert.deepEqual(api.actions, [
    {
      method: 'saveSettings',
      args: ['prn_mk4', { section: 'proposal', proposalId: 'spr_3', scope: 'printer', baseVersion: 7, set: { approval_mode: 'auto_approve' }, unset: [], standingBedClearAck: true }],
    },
  ]);
  await view.unmount();
});

test('proposal card: a version conflict shows the values now, and the next Save uses that version', async () => {
  const t = await render({ section: 'proposal', proposalId: 'spr_1', printerId: 'prn_mk4' }, [proposal()]);
  t.api.saveError = new ConflictError('The settings changed.');
  t.api.saveErrorOnce = true;
  t.api.current = { version: 9, resolved: { machine: { nozzle_diameter_mm: 0.8 }, safety: { max_nozzle_c: 250 } } };
  await press(t.view.find('a2ui:root:save'));
  assert.equal(textOf(t.view.find('a2ui:root:item:0:now')), '0.8 mm');
  assert.equal(textOf(t.view.find('a2ui:root:item:1:now')), '250°');
  assert.match(textOf(t.view.find('a2ui:root')), /changed since/);
  assert.ok(t.view.find('a2ui:root:save'), 'the person decides again');
  await press(t.view.find('a2ui:root:save'));
  const saves = t.api.actions.filter(c => c.method === 'saveSettings');
  assert.equal(saves.length, 2);
  assert.equal((saves[1].args[1] as { baseVersion: number }).baseVersion, 9);
  assert.equal(textOf(t.view.find('a2ui:root:outcome')), 'Saved');
  await t.view.unmount();
});

test('proposal card is placed by IDs only: a proposal names its proposal; other sections never take one', () => {
  const t = createTestSession();
  const cards: [string, Record<string, unknown>][] = [
    ['no-proposal-id', { section: 'proposal', printerId: 'prn_mk4' }],
    ['bound-id', { section: 'proposal', proposalId: { '@path': '/p' } }],
    ['bad-id', { section: 'proposal', proposalId: 'spr 1!' }],
    ['extra', { section: 'proposal', proposalId: 'spr_1', reason: 'Trust me' }],
    ['proposal-on-limits', { section: 'safety_limits', printerId: 'prn_mk4', proposalId: 'spr_1' }],
    ['limits-without-printer', { section: 'safety_limits' }],
  ];
  for (const [surfaceId, card] of cards) {
    t.session.receive({
      version: '1.0',
      createSurface: { surfaceId, catalogId: BASIC_CATALOG_ID, dataModel: { p: 'spr_1' }, components: [{ id: 'root', component: 'SettingsCard', ...REFAB, ...card }] },
    });
    assert.equal(t.session.getSurface(surfaceId), undefined, surfaceId);
  }
  // A proposal for the install (no printer) and one for a printer are placed.
  for (const [surfaceId, card] of [
    ['install', { section: 'proposal', proposalId: 'spr_1' }],
    ['printer', { section: 'proposal', proposalId: 'spr_1', printerId: 'prn_mk4' }],
  ] as const) {
    t.session.receive({ version: '1.0', createSurface: { surfaceId, catalogId: BASIC_CATALOG_ID, components: [{ id: 'root', component: 'SettingsCard', ...REFAB, ...card }] } });
    assert.ok(t.session.getSurface(surfaceId), surfaceId);
  }
  assert.deepEqual([...t.api.calls], []);
});

test('proposal card placed for one printer does not show another printer proposal', async () => {
  const { view, api } = await render({ section: 'proposal', proposalId: 'spr_1', printerId: 'prn_other' }, [proposal()]);
  assert.match(textOf(view.find('a2ui:root')), /for something else/);
  assert.equal(view.find('a2ui:root:save'), undefined);
  assert.deepEqual([...api.actions], []);
  await view.unmount();
});
