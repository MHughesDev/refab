// Settings → Assistant's shared reader and rules (app-ui.md, app-socket.md;
// ADR-0038): the routes, what Save sends, the key's state for an origin, and
// the words.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { RefabApi, RefabApiError } from '../src/api/client.ts';
import type { ApiRequest, ApiTransport } from '../src/api/transport.ts';
import { keyWords, valueWords } from '../src/status/logbook.ts';
import {
  addressRefusal,
  changeFrom,
  changesTarget,
  chatNoticeButton,
  checkAfterSave,
  isAssistantProposal,
  proposalChange,
  checkView,
  chooseProvider,
  displayOrigin,
  formFrom,
  formProblem,
  keyOrigin,
  keyState,
  keyStatusText,
  originOf,
  tokens,
  usageLine,
} from '../src/assistant/settings.ts';
import type { AssistantDocument, AssistantSettings } from '../src/assistant/settings.ts';

const SAVED: AssistantSettings = {
  provider: 'openai_compatible',
  base_url: 'https://openrouter.ai/api/v1',
  model: 'openai/gpt-x',
  monthly_cap_tokens: 5_000_000,
  retention_days: 90,
  version: 4,
};

function doc(settings: AssistantSettings, key: { set: boolean; origin: string | null }): AssistantDocument {
  return {
    settings,
    keys: { model_api_key: { set: false }, openai_compatible_api_key: { ...key, matches: key.origin === originOf(settings.base_url) } },
    usage: { month: '2026-12', used_tokens: 1_200_000, cap_tokens: settings.monthly_cap_tokens, estimated: false },
    status: { available: true, provider: settings.provider },
    check: null,
  };
}

function recording(answer: (r: ApiRequest) => { status: number; body: string }): { api: RefabApi; sent: ApiRequest[] } {
  const sent: ApiRequest[] = [];
  const transport: ApiTransport = {
    request: async r => {
      sent.push(r);
      return answer(r);
    },
  };
  return { api: new RefabApi(transport), sent };
}

test('origins_are_the_servers_scheme_host_and_port', () => {
  assert.equal(originOf('https://OpenRouter.ai/api/v1'), 'https://openrouter.ai:443');
  assert.equal(originOf('http://127.0.0.1:11434/v1'), 'http://127.0.0.1:11434');
  assert.equal(originOf('http://192.168.1.20/v1'), 'http://192.168.1.20:80');
  assert.equal(originOf('http://[::1]:8080/v1'), 'http://[::1]:8080');
  assert.equal(originOf('https://example.com:443?x'), 'https://example.com:443');
  assert.equal(originOf('ftp://example.com'), null);
  assert.equal(originOf('not a url'), null);
  assert.equal(originOf(''), null);
  assert.equal(originOf(null), null);
  assert.equal(displayOrigin('https://openrouter.ai:443'), 'https://openrouter.ai');
  assert.equal(displayOrigin('http://127.0.0.1:11434'), 'http://127.0.0.1:11434');
});

test('save_sends_only_what_changed_with_the_version', () => {
  const form = formFrom(SAVED);
  assert.equal(changeFrom(SAVED, form), null, 'nothing changed: nothing to send');
  assert.deepEqual(changeFrom(SAVED, { ...form, model: 'llama3.1:8b' }), { base_version: 4, model: 'llama3.1:8b' });
  // Off keeps the address and the model for later.
  const off = chooseProvider(form, 'none');
  assert.deepEqual(changeFrom(SAVED, off), { base_version: 4, provider: 'none' });
  // Anthropic starts with its default model.
  const anthropic = chooseProvider(form, 'anthropic');
  assert.equal(anthropic.model, 'claude-sonnet-5-5');
  assert.deepEqual(changeFrom(SAVED, anthropic), { base_version: 4, provider: 'anthropic', model: 'claude-sonnet-5-5' });
  // OpenAI-compatible needs an address and a model before Save.
  const fresh: AssistantSettings = { ...SAVED, provider: 'anthropic', base_url: null, model: 'claude-sonnet-5-5' };
  const openai = chooseProvider(formFrom(fresh), 'openai_compatible');
  assert.equal(openai.model, '');
  assert.equal(formProblem(openai), 'Enter the address.');
  assert.equal(changeFrom(fresh, openai), null);
  const filled = { ...openai, baseUrl: 'http://127.0.0.1:11434/v1', model: 'llama3.1:8b' };
  const change = changeFrom(fresh, filled);
  assert.deepEqual(change, { base_version: 4, provider: 'openai_compatible', base_url: 'http://127.0.0.1:11434/v1', model: 'llama3.1:8b' });
  assert.equal(changesTarget(change!), true);
  assert.equal(changesTarget({ base_version: 4, retention_days: 30 }), false);
  // Numbers.
  assert.equal(formProblem({ ...form, cap: '5 M' }), 'The monthly limit is a whole number of tokens.');
  assert.equal(formProblem({ ...form, retention: '0' }), 'Keep chat for 1 to 3650 days.');
  assert.deepEqual(changeFrom(SAVED, { ...form, cap: '2000000', retention: '30' }), { base_version: 4, monthly_cap_tokens: 2_000_000, retention_days: 30 });
});

test('the_key_is_asked_again_for_another_origin', () => {
  const d = doc(SAVED, { set: true, origin: 'https://openrouter.ai:443' });
  const form = formFrom(SAVED);
  assert.deepEqual(keyState(d, form), { kind: 'set', origin: 'https://openrouter.ai:443' });
  assert.equal(keyStatusText(keyState(d, form)), 'Set for https://openrouter.ai');
  // A path change on the same origin keeps the key.
  assert.equal(keyState(d, { ...form, baseUrl: 'https://openrouter.ai/other/v1' }).kind, 'set');
  // Another origin typed on the screen: asked again, before anything is saved.
  const typed = { ...form, baseUrl: 'http://192.168.1.20:1234/v1' };
  assert.equal(keyStatusText(keyState(d, typed)), 'Enter it again for the new address');
  // And the key waits for the address to be saved.
  assert.equal(keyOrigin(SAVED, typed), null);
  assert.equal(keyOrigin(SAVED, form), 'https://openrouter.ai:443');
  // Saved at another origin: the server says it does not match.
  const moved = doc({ ...SAVED, base_url: 'http://192.168.1.20:1234/v1' }, { set: true, origin: 'https://openrouter.ai:443' });
  assert.equal(keyState(moved, formFrom(moved.settings)).kind, 'enter_again');
  assert.equal(keyStatusText(keyState(doc(SAVED, { set: false, origin: null }), form)), 'Not set');
  // Anthropic and Off.
  assert.deepEqual(keyState(d, { provider: 'anthropic', baseUrl: '' }), { kind: 'not_set' });
  assert.deepEqual(keyState(d, { provider: 'none', baseUrl: '' }), { kind: 'none' });
});

test('words_for_checks_addresses_and_usage', () => {
  assert.deepEqual(checkView({ outcome: 'works', message: "Works. The model can use Refab's tools." }), {
    label: 'Works',
    tone: 'ok',
    message: "Works. The model can use Refab's tools.",
  });
  assert.equal(checkView({ outcome: 'no_tool_calls', message: '' }).label, "Can't use tools");
  assert.equal(checkView({ outcome: 'key_refused', message: 'The key was refused.' }).tone, 'attention');
  assert.equal(checkView({ outcome: 'unreachable', message: "Can't reach the address. Nothing answered." }).label, "Can't reach it");
  assert.equal(addressRefusal('http_needs_local_address'), 'Use https for this address.');
  assert.equal(addressRefusal('credentials_in_url'), 'Remove the name and password from the address.');
  assert.equal(addressRefusal('query_or_fragment'), 'Remove the part after ? or #.');
  assert.equal(addressRefusal('own_address'), "That's Refab's own address.");
  assert.equal(tokens(1_200_000), '1.2 M');
  assert.equal(tokens(5_000_000), '5 M');
  assert.equal(tokens(350_000), '350 k');
  assert.equal(tokens(42), '42');
  assert.equal(usageLine({ month: '2026-12', used_tokens: 1_200_000, cap_tokens: 5_000_000, estimated: false }), '1.2 M of 5 M tokens this month');
  assert.equal(usageLine({ month: '2026-12', used_tokens: 1_200_000, cap_tokens: 5_000_000, estimated: true }), 'about 1.2 M of 5 M tokens this month');
  assert.equal(chatNoticeButton('no_api_key', undefined), 'enter_key');
  assert.equal(chatNoticeButton('tools_unsupported', undefined), 'settings');
  assert.equal(chatNoticeButton('model_unreachable', 'The address has no such model or API. Check it in Settings.'), 'settings');
  assert.equal(chatNoticeButton('model_unreachable', "Can't reach the model. Try again later."), null);
  assert.equal(chatNoticeButton('usage_cap_reached', undefined), null);
});

test('the_routes_the_reader_calls', async () => {
  const { api, sent } = recording(r => {
    if (r.path === '/v1/assistant/models') return { status: 200, body: JSON.stringify({ models: ['llama3.1:8b'] }) };
    if (r.method === 'PUT' || r.method === 'DELETE') return { status: 204, body: '' };
    if (r.path === '/v1/assistant/check') return { status: 200, body: JSON.stringify({ outcome: 'works', message: 'Works.' }) };
    return { status: 200, body: JSON.stringify(doc(SAVED, { set: false, origin: null })) };
  });
  await api.getAssistant();
  await api.changeAssistantSettings({ base_version: 4, model: 'x' });
  await api.checkAssistantConnection();
  assert.deepEqual(await api.listAssistantModels(), ['llama3.1:8b']);
  await api.putModelKey('openai-compatible-api-key', 'sk-or-SECRET', 'https://openrouter.ai:443');
  await api.putModelKey('model-api-key', 'sk-ant-SECRET', 'https://ignored.example:443');
  await api.removeModelKey('model-api-key');
  assert.deepEqual(
    sent.map(r => `${r.method} ${r.path}`),
    [
      'GET /v1/assistant',
      'PATCH /v1/assistant/settings',
      'POST /v1/assistant/check',
      'GET /v1/assistant/models',
      'PUT /v1/secrets/openai-compatible-api-key',
      'PUT /v1/secrets/model-api-key',
      'DELETE /v1/secrets/model-api-key',
    ],
  );
  assert.deepEqual(JSON.parse(sent[1].body!), { base_version: 4, model: 'x' });
  assert.deepEqual(JSON.parse(sent[4].body!), { value: 'sk-or-SECRET', origin: 'https://openrouter.ai:443' });
  // The Anthropic key never carries an origin.
  assert.deepEqual(JSON.parse(sent[5].body!), { value: 'sk-ant-SECRET' });
});

test('an_error_keeps_its_details', async () => {
  const { api } = recording(() => ({
    status: 422,
    body: JSON.stringify({ error: { code: 'invalid_value', message: 'the address is refused', key: 'assistant.base_url', detail: { reason: 'own_address' } } }),
  }));
  await assert.rejects(api.changeAssistantSettings({ base_version: 1, base_url: 'http://127.0.0.1:47100/v1' }), (e: unknown) => {
    assert.ok(e instanceof RefabApiError);
    assert.equal(e.code, 'invalid_value');
    assert.equal(e.details.key, 'assistant.base_url');
    assert.deepEqual(e.details.detail, { reason: 'own_address' });
    return true;
  });
});

// --- A proposal of the Assistant's settings (M1-32) ---------------------------------

test('an Assistant proposal is saved as one change with base_version and proposal_id', () => {
  assert.deepEqual(
    proposalChange(
      {
        set: { 'assistant.provider': 'openai_compatible', 'assistant.base_url': ' http://127.0.0.1:11434/v1 ', 'assistant.model': 'llama3.1:8b', 'assistant.retention_days': 30 },
        unset: [],
      },
      4,
      'spr_1',
    ),
    { base_version: 4, proposal_id: 'spr_1', provider: 'openai_compatible', base_url: 'http://127.0.0.1:11434/v1', model: 'llama3.1:8b', retention_days: 30 },
  );
  assert.deepEqual(proposalChange({ set: {}, unset: ['assistant.base_url'] }, 2, 'spr_2'), { base_version: 2, proposal_id: 'spr_2', base_url: null });
  // Only the address may be cleared; nothing else and no other key is sent.
  assert.throws(() => proposalChange({ set: {}, unset: ['assistant.model'] }, 1, 'spr_3'));
  assert.throws(() => proposalChange({ set: { approval_mode: 'auto_approve' }, unset: [] }, 1, 'spr_3'));
  assert.throws(() => proposalChange({ set: { 'assistant.provider': 'evil' }, unset: [] }, 1, 'spr_3'));
  assert.throws(() => proposalChange({ set: { 'assistant.monthly_cap_tokens': 1.5 }, unset: [] }, 1, 'spr_3'));
});

test("which proposals are the Assistant's own, and when a save is checked", () => {
  const item = (key: string) => ({ key });
  assert.equal(isAssistantProposal({ scope: 'install', items: [item('assistant.model')] }), true);
  assert.equal(isAssistantProposal({ scope: 'install', items: [item('assistant.model'), item('default_approval_mode')] }), false);
  assert.equal(isAssistantProposal({ scope: 'printer', items: [item('assistant.model')] }), false);
  assert.equal(isAssistantProposal({ scope: 'install', items: [] }), false);
  const s: AssistantSettings = { provider: 'anthropic', base_url: null, model: 'claude-sonnet-5-5', monthly_cap_tokens: 5, retention_days: 9, version: 1 };
  assert.equal(checkAfterSave(s, { ...s, model: 'claude-opus-5-5' }), true);
  assert.equal(checkAfterSave(s, { ...s, monthly_cap_tokens: 6 }), false);
  assert.equal(checkAfterSave(s, { ...s, provider: 'none' }), false);
  assert.equal(keyWords('assistant.monthly_cap_tokens'), 'Monthly limit');
  assert.equal(valueWords('assistant.retention_days', 30), '30 days');
  assert.equal(valueWords('assistant.provider', 'none'), 'Off');
  assert.equal(valueWords('assistant.provider', 'openai_compatible'), 'OpenAI-compatible');
});
