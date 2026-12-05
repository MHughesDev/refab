// Settings → Assistant on the phone (ADR-0038; app-ui.md "Settings →
// Assistant", app-socket.md "Settings", "Check connection", "The model API
// keys"), and the chat when the Assistant is off or cannot use tools.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { act } from 'react-test-renderer';
import { mountApp } from '../testkit/app.ts';
import type { Mounted } from '../testkit/render.ts';
import { fire, flush, isDisabled, press, textOf } from '../testkit/render.ts';
import { RECORDED_CHECKS } from './assistant-pc.ts';
import { FramePc } from './frame-pc.ts';
import { backToChat, openAssistantAdvanced, openAssistantSettings, openMenu } from './nav.ts';

/** Calls a control's onPress without a press event, as code (not a person) would. */
async function callWithoutATap(view: Mounted, testID: string): Promise<void> {
  const node = view.find(testID);
  assert.ok(node, `${testID} is on screen`);
  await act(async () => {
    (node.props.onPress as (e?: unknown) => void)(undefined);
  });
  await flush();
}

const actionsOf = (pc: FramePc): string[] => pc.actions.map(r => `${r.method} ${r.path}`);

test('provider_change_saves_only_on_a_persons_tap', async () => {
  const pc = new FramePc();
  const { view } = await mountApp({ paired: true, pc });
  await openAssistantAdvanced(view);
  assert.ok(pc.requests.some(r => r.method === 'GET' && r.path === '/v1/assistant'), 'the screen reads the settings');
  assert.equal(view.find('assistant:provider:anthropic')?.props.accessibilityState.checked, true);
  assert.match(textOf(view.find('assistant-settings')), /Claude, with your Anthropic API key\./);
  assert.equal(isDisabled(view.find('assistant:save')), true, 'nothing changed: nothing to save');

  // Choosing a provider and typing send nothing.
  await press(view.find('assistant:provider:openai_compatible'));
  assert.equal(view.find('assistant:provider:openai_compatible')?.props.accessibilityState.checked, true);
  assert.equal(textOf(view.find('assistant:provider:note')), 'Smaller models may use tools less reliably.');
  assert.equal(view.find('assistant:model')?.props.value, '', 'the person types or picks a model');
  assert.equal(isDisabled(view.find('assistant:save')), true, 'an address and a model first');
  assert.equal(textOf(view.find('assistant:problem')), 'Enter the address.');
  await fire(view.find('assistant:address'), 'onChangeText', 'http://127.0.0.1:11434/v1');
  await fire(view.find('assistant:model'), 'onChangeText', 'llama3.1:8b');
  assert.equal(isDisabled(view.find('assistant:save')), false);
  assert.deepEqual(actionsOf(pc), [], 'choosing and typing sent nothing');

  // Code calling Save without a person's press sends nothing either.
  await callWithoutATap(view, 'assistant:save');
  assert.deepEqual(actionsOf(pc), []);

  // The person's press: one change, with the version they saw, then the check.
  await press(view.find('assistant:save'));
  assert.deepEqual(actionsOf(pc), ['PATCH /v1/assistant/settings', 'POST /v1/assistant/check']);
  assert.deepEqual(JSON.parse(pc.actions[0].body ?? '{}'), {
    base_version: 1,
    provider: 'openai_compatible',
    base_url: 'http://127.0.0.1:11434/v1',
    model: 'llama3.1:8b',
  });
  assert.equal(textOf(view.find('assistant:check:label')), 'Works');
  assert.equal(pc.assistant.settings.provider, 'openai_compatible');

  // Off: only the provider goes; the address and the model are kept for later; no check.
  await press(view.find('assistant:provider:none'));
  assert.equal(view.find('assistant:key'), undefined, 'no key under Off');
  assert.equal(view.find('assistant:check'), undefined, 'no check under Off');
  await press(view.find('assistant:save'));
  assert.deepEqual(JSON.parse(pc.actions[2].body ?? '{}'), { base_version: 2, provider: 'none' });
  assert.equal(pc.actions.length, 3, 'no check after a switch to Off');
  assert.equal(pc.assistant.settings.base_url, 'http://127.0.0.1:11434/v1');
  assert.equal(pc.assistant.settings.model, 'llama3.1:8b');

  // Saved somewhere else meanwhile: the screen shows the values now, and nothing changed.
  pc.assistant.settings = { ...pc.assistant.settings, retention_days: 30, version: 9 };
  await fire(view.find('assistant:cap'), 'onChangeText', '2000000');
  await press(view.find('assistant:save'));
  assert.match(textOf(view.find('assistant:save:status')), /changed somewhere else/);
  assert.equal(view.find('assistant:retention')?.props.value, '30');
  assert.equal(view.find('assistant:cap')?.props.value, '5000000');
  assert.equal(pc.assistant.settings.monthly_cap_tokens, 5_000_000);

  // None of it went to the Assistant.
  assert.equal(pc.framesFromApp.length, 0, JSON.stringify(pc.framesFromApp));
  await view.unmount();
});

test('key_field_is_a_secure_input_and_never_shown_again', async () => {
  const SECRET = 'sk-ant-api03-VERY-SECRET-KEY';
  const pc = new FramePc();
  pc.assistant.anthropicKey = false;
  const { view } = await mountApp({ paired: true, pc });
  // No key field anywhere in the chat: the composer is the only input there.
  assert.deepEqual(
    view.findAll(n => typeof n.props.onChangeText === 'function').map(n => String(n.props.testID)),
    ['chat:input'],
  );

  await openAssistantAdvanced(view);
  assert.equal(textOf(view.find('assistant:key:status')), 'Not set');
  // W-11: without a key the field is open at once, first on the screen.
  assert.equal(view.find('assistant:key:enter'), undefined);
  assert.equal(view.find('assistant:key:remove'), undefined);
  const field = view.find('assistant:key:control');
  assert.ok(field);
  assert.equal(field.props.secureTextEntry, true);
  assert.equal(field.props.value, '', 'never filled in');
  assert.equal(field.props.autoComplete, 'off');
  assert.equal(field.props.importantForAutofill, 'no');
  assert.equal(field.props.autoCorrect, false);
  await fire(field, 'onChangeText', SECRET);
  assert.ok(!view.text().includes(SECRET), 'not drawn as text');

  // Code calling Save key without a press sends nothing.
  await callWithoutATap(view, 'assistant:key:save');
  assert.deepEqual(actionsOf(pc), []);
  await press(view.find('assistant:key:save'));

  // Sent once, to the secret store only, without an origin.
  const puts = pc.actions.filter(r => r.path === '/v1/secrets/model-api-key');
  assert.equal(puts.length, 1);
  assert.equal(puts[0].method, 'PUT');
  assert.deepEqual(JSON.parse(puts[0].body ?? '{}'), { value: SECRET });
  for (const r of pc.requests.filter(r => r !== puts[0])) assert.ok(!JSON.stringify(r).includes(SECRET), JSON.stringify(r));
  assert.ok(!JSON.stringify(pc.framesFromApp).includes(SECRET), 'never on the app socket');
  // The field empties and closes; the screen shows only that a key is set.
  assert.equal(view.find('assistant:key:control'), undefined);
  assert.equal(textOf(view.find('assistant:key:status')), 'Set');
  assert.equal(textOf(view.find('assistant:key:enter')), 'Replace');
  assert.ok(!view.text().includes(SECRET));

  // Opened again: still never shown.
  await backToChat(view);
  await openAssistantAdvanced(view);
  assert.equal(textOf(view.find('assistant:key:status')), 'Set');
  await press(view.find('assistant:key:enter'));
  assert.equal(view.find('assistant:key:control')?.props.value, '');
  assert.ok(!view.text().includes(SECRET));

  // Remove.
  await backToChat(view);
  await openAssistantAdvanced(view);
  await press(view.find('assistant:key:remove'));
  assert.equal(pc.actions.at(-1)?.method, 'DELETE');
  assert.equal(pc.actions.at(-1)?.path, '/v1/secrets/model-api-key');
  assert.equal(textOf(view.find('assistant:key:status')), 'Not set');
  await view.unmount();
});

test('changing_the_address_asks_for_the_key_again', async () => {
  const pc = new FramePc();
  Object.assign(pc.assistant.settings, { provider: 'openai_compatible', base_url: 'https://openrouter.ai/api/v1', model: 'meta-llama/llama-3.1-8b-instruct' });
  pc.assistant.openaiKeyOrigin = 'https://openrouter.ai:443';
  const { view } = await mountApp({ paired: true, pc });
  await openAssistantAdvanced(view);
  assert.equal(textOf(view.find('assistant:key:optional')), 'Optional');
  assert.match(textOf(view.find('assistant:key')), /Most models on your own PC need no key\./);
  assert.equal(textOf(view.find('assistant:key:status')), 'Set for https://openrouter.ai');

  // A path change on the same origin keeps the key.
  await fire(view.find('assistant:address'), 'onChangeText', 'https://openrouter.ai/api/v2');
  assert.equal(textOf(view.find('assistant:key:status')), 'Set for https://openrouter.ai');

  // Another origin on the screen: asked again at once, and the key waits for the address to be saved.
  await fire(view.find('assistant:address'), 'onChangeText', 'http://192.168.1.20:1234/v1');
  assert.equal(textOf(view.find('assistant:key:status')), 'Enter it again for the new address');
  assert.equal(isDisabled(view.find('assistant:key:enter')), true);
  assert.equal(textOf(view.find('assistant:key:wait')), 'Save the address first.');
  assert.ok(view.find('assistant:key:remove'), 'the old key can be removed');
  assert.deepEqual(actionsOf(pc), []);

  await press(view.find('assistant:save'));
  assert.deepEqual(JSON.parse(pc.actions[0].body ?? '{}'), { base_version: 1, base_url: 'http://192.168.1.20:1234/v1' });
  // Saved: the server will not send the old key there; the person enters the new one.
  assert.equal(textOf(view.find('assistant:key:status')), 'Enter it again for the new address');
  assert.equal(isDisabled(view.find('assistant:key:enter')), false);
  assert.equal(view.find('assistant:key:wait'), undefined);
  await press(view.find('assistant:key:enter'));
  await fire(view.find('assistant:key:control'), 'onChangeText', 'lm-studio-KEY');
  await press(view.find('assistant:key:save'));
  const put = pc.actions.find(r => r.method === 'PUT');
  assert.equal(put?.path, '/v1/secrets/openai-compatible-api-key');
  assert.deepEqual(JSON.parse(put?.body ?? '{}'), { value: 'lm-studio-KEY', origin: 'http://192.168.1.20:1234' });
  assert.equal(textOf(view.find('assistant:key:status')), 'Set for http://192.168.1.20:1234');

  // The address changed on another screen before the key was saved: nothing is stored, and the screen says so.
  pc.assistant.settings = { ...pc.assistant.settings, base_url: 'https://api.together.xyz/v1', version: pc.assistant.settings.version + 1 };
  await press(view.find('assistant:key:enter'));
  await fire(view.find('assistant:key:control'), 'onChangeText', 'another-KEY');
  await press(view.find('assistant:key:save'));
  assert.equal(textOf(view.find('assistant:key:result')), 'The address changed. Check it, then enter the key again.');
  assert.equal(pc.assistant.openaiKeyOrigin, 'http://192.168.1.20:1234', 'nothing stored for the other address');
  assert.equal(view.find('assistant:address')?.props.value, 'https://api.together.xyz/v1', 'the screen shows the address now');
  assert.equal(textOf(view.find('assistant:key:status')), 'Enter it again for the new address');
  await view.unmount();
});

test('check_connection_result_in_plain_words', async () => {
  const pc = new FramePc();
  Object.assign(pc.assistant.settings, { provider: 'openai_compatible', base_url: 'http://127.0.0.1:11434/v1', model: 'llama3.1:8b' });
  pc.assistant.lastCheck = { ...RECORDED_CHECKS.key_refused, at: '2030-03-17T17:46:40Z', provider: 'openai_compatible', base_url: 'http://127.0.0.1:11434/v1', model: 'llama3.1:8b' };
  pc.assistant.usage = { month: '2030-03', used_tokens: 1_200_000, estimated: true };
  const { view } = await mountApp({ paired: true, pc });
  await openAssistantAdvanced(view);

  // The last check of the saved settings shows when the screen opens.
  assert.equal(textOf(view.find('assistant:check:label')), 'Key refused');
  assert.equal(textOf(view.find('assistant:check:message')), 'The key was refused.');
  // The usage, estimated.
  assert.equal(textOf(view.find('assistant:usage')), 'about 1.2 M of 5 M tokens this month');
  assert.equal(textOf(view.find('assistant:usage:estimated')), "This address doesn't report usage, so Refab estimates it.");

  // Each outcome: its mark and the server's one line, from a recorded answer.
  const expected = [
    ['works', 'Works', "Works. The model can use Refab's tools.", 'ready'],
    ['no_tool_calls', "Can't use tools", "Reached, but this model can't use tools. Choose a model that supports tool calling.", 'needsYou'],
    ['key_refused', 'Key refused', 'The key was refused.', 'needsYou'],
    ['unreachable', "Can't reach it", "Can't reach the address. Nothing answered.", 'needsYou'],
  ] as const;
  for (const [outcome, label, message] of expected) {
    pc.assistant.checks = [outcome];
    await press(view.find('assistant:check'));
    assert.equal(textOf(view.find('assistant:check:label')), label, outcome);
    assert.equal(textOf(view.find('assistant:check:message')), message, outcome);
    assert.ok(!/works|no_tool_calls|key_refused|unreachable|_/.test(textOf(view.find('assistant:check:result'))), 'no raw outcome name');
  }
  assert.equal(pc.actions.filter(r => r.path === '/v1/assistant/check').length, 4);

  // A check that does not run says why.
  pc.assistant.checkRefused = { status: 429, code: 'rate_limited' };
  await press(view.find('assistant:check'));
  assert.equal(textOf(view.find('assistant:check:message')), 'Wait a minute, then check again.');
  pc.assistant.checkRefused = { status: 409, code: 'check_running' };
  await press(view.find('assistant:check'));
  assert.equal(textOf(view.find('assistant:check:message')), 'A check is already running.');

  // The models the address lists are suggestions the person picks from.
  await press(view.find('assistant:model:choose'));
  assert.equal(textOf(view.find('assistant:model:pick:1')), 'qwen2.5:7b');
  await press(view.find('assistant:model:pick:1'));
  assert.equal(view.find('assistant:model')?.props.value, 'qwen2.5:7b');
  assert.equal(pc.actions.filter(r => r.method === 'PATCH').length, 0, 'picking saves nothing');

  // A refused address says why, in the rule's words, and nothing changes.
  pc.assistant.refuse['http://8.8.8.8/v1'] = 'http_needs_local_address';
  pc.assistant.refuse['http://me:pw@192.168.1.5/v1'] = 'credentials_in_url';
  await fire(view.find('assistant:address'), 'onChangeText', 'http://8.8.8.8/v1');
  await press(view.find('assistant:save'));
  assert.equal(textOf(view.find('assistant:address:error')), 'Use https for this address.');
  await fire(view.find('assistant:address'), 'onChangeText', 'http://me:pw@192.168.1.5/v1');
  await press(view.find('assistant:save'));
  assert.equal(textOf(view.find('assistant:address:error')), 'Remove the name and password from the address.');
  assert.equal(pc.assistant.settings.base_url, 'http://127.0.0.1:11434/v1');
  assert.equal(pc.framesFromApp.length, 0);
  await view.unmount();
});

test('assistant_off_notice_points_to_the_windows_app', async () => {
  const pc = new FramePc();
  pc.assistant.settings.provider = 'none';
  const { view } = await mountApp({ paired: true, pc });
  pc.push({ type: 'assistant.text', message_id: 'asm_1', text: 'Your cube is printing.' });
  pc.push({
    type: 'assistant.status',
    available: false,
    reason: 'turned_off',
    message: 'The Assistant is off. Turn it on in Settings, or connect Claude or another agent on your PC.',
  } as never);
  await flush();

  // In place of the composer and the suggestions: the notice, the Windows app, and the way back.
  assert.equal(textOf(view.find('assistant-off:heading')), 'The Assistant is off');
  assert.equal(textOf(view.find('assistant-off:line')), 'Use Claude or another agent on your PC: open the Windows app, then Phones & agents.');
  assert.equal(textOf(view.find('assistant-off:settings')), 'Assistant settings');
  assert.equal(view.find('composer'), undefined);
  assert.equal(view.find('chat:input'), undefined);
  assert.equal(view.byTestId(/^suggestion:/).length, 0);
  assert.equal(view.find('degraded'), undefined, 'one notice, not two');
  // The earlier messages stay.
  assert.match(textOf(view.find('chat:messages')), /Your cube is printing\./);
  // The frame needs no model: the header, Stop, the chips and the approval card.
  assert.ok(view.find('header'));
  assert.equal(isDisabled(view.find('header:stop')), false);
  assert.ok(view.find('chip:prn_ender3'));
  assert.ok(view.find('approval-pin'), 'the waiting approval card is pinned');
  await openMenu(view);
  assert.equal(isDisabled(view.find('kill-switch')), false);
  await backToChat(view);

  await press(view.find('assistant-off:settings'));
  assert.ok(view.find('assistant-settings'), 'Settings → Assistant opens');
  assert.equal(view.find('assistant:provider:none')?.props.accessibilityState.checked, true);
  assert.equal(pc.framesFromApp.length, 0);
  await view.unmount();
});

test('assistant_off_notice_points_to_the_windows_app: a model that cannot use tools, or an address it cannot reach', async () => {
  const pc = new FramePc();
  const { view } = await mountApp({ paired: true, pc });
  pc.push({ type: 'assistant.status', available: false, reason: 'tools_unsupported', message: "This model can't use Refab's tools. Choose another model in Settings." } as never);
  await flush();
  // The status's message, as is, with the one button that fixes it; the composer stays, closed.
  assert.equal(textOf(view.find('degraded')).startsWith("This model can't use Refab's tools. Choose another model in Settings."), true);
  assert.ok(view.find('composer'));
  assert.equal(view.find('chat:input')?.props.editable, false);
  await press(view.find('degraded:settings'));
  assert.ok(view.find('assistant-settings'));
  await backToChat(view);

  pc.push({ type: 'assistant.status', available: false, reason: 'model_unreachable', message: 'Refab uses http only on this PC or your local network. Use https for this address.' });
  await flush();
  assert.ok(view.find('degraded:settings'), 'the address: Assistant settings');
  pc.push({ type: 'assistant.status', available: false, reason: 'model_unreachable', message: "Can't reach the model. Try again later." });
  await flush();
  assert.equal(view.find('degraded:settings'), undefined, 'a model that is down: nothing to fix here');
  assert.equal(textOf(view.find('degraded')), "Can't reach the model. Try again later.");
  await view.unmount();
});

test('assistant_without_key_is_calm', async () => {
  // W-11 (ADR-0060 item 8): no key is a calm state, not an error.
  const pc = new FramePc();
  pc.assistant.anthropicKey = false;
  const { view } = await mountApp({ paired: true, pc });
  await openAssistantSettings(view);
  assert.equal(textOf(view.find('assistant:no-key:title')), 'Use Claude on this PC, or add a key');
  assert.match(textOf(view.find('assistant:no-key')), /Claude Code and Claude Desktop on your PC already use Refab/);
  // The key first, its field open; nothing in the error colour.
  assert.ok(view.find('assistant:key:control'), 'the key field is open');
  assert.equal(view.byTestId(/error$/).length, 0);
  // `Advanced` is closed: provider, address, model, limit, retention and Save are inside it.
  assert.equal(view.find('assistant:advanced')?.props.accessibilityState.expanded, false);
  for (const hidden of ['assistant:advanced:body', 'assistant:provider:anthropic', 'assistant:model', 'assistant:cap', 'assistant:retention', 'assistant:check', 'assistant:save']) {
    assert.equal(view.find(hidden), undefined, hidden);
  }
  await press(view.find('assistant:advanced'));
  assert.ok(view.find('assistant:advanced:body'));
  assert.ok(view.find('assistant:save'));
  assert.deepEqual(actionsOf(pc), [], 'opening Advanced sends nothing');

  // The chat says the same, with `Add a key` (opens this screen).
  await backToChat(view);
  pc.push({ type: 'assistant.status', available: false, reason: 'no_api_key' });
  await flush();
  assert.match(textOf(view.find('degraded')), /Use Claude on this PC, or add a key/);
  assert.equal(textOf(view.find('degraded:enter-key')), 'Add a key');
  await view.unmount();
});

test('saving_a_key_checks_at_once', async () => {
  const pc = new FramePc();
  pc.assistant.anthropicKey = false;
  const { view } = await mountApp({ paired: true, pc });
  await openAssistantSettings(view);
  const key = 'sk-ant-api03-not-a-real-key-0123456789';
  await fire(view.find('assistant:key:control'), 'onChangeText', key);
  await press(view.find('assistant:key:save'));
  await flush();
  // One tap: the key to the PC's secret store, then the check, and nothing else.
  assert.deepEqual(actionsOf(pc), ['PUT /v1/secrets/model-api-key', 'POST /v1/assistant/check']);
  // The outcome is shown beside the key, with `Advanced` still closed.
  assert.ok(view.find('assistant:check:result') ?? view.find('assistant:check:message'), 'the check outcome is shown');
  assert.equal(view.find('assistant:advanced:body'), undefined);
  assert.ok(!view.text().includes(key));
  await view.unmount();
});
