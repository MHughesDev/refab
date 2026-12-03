// The Assistant chat's shared state (app-socket.md, desktop-app.md "Assistant").

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { addItem, assistantNotice, chatFromHistory, mergeHistory, statusOf } from '../src/assistant/chat.ts';

test('history_becomes_chat_lines_and_lines_are_not_repeated', () => {
  const history = chatFromHistory([
    { message_id: 'msg_1', role: 'user', text: 'Print the benchy', at: '2027-01-15T10:00:00Z' },
    { message_id: 'asm_1', role: 'assistant', text: 'On the Ender 3?', at: '2027-01-15T10:00:01Z' },
  ]);
  assert.deepEqual(history.map(i => i.kind), ['me', 'assistant']);
  const again = addItem(history, { kind: 'assistant', id: 'asm_1', text: 'On the Ender 3?' });
  assert.equal(again.length, 2);
  const live = [
    { kind: 'assistant' as const, id: 'asm_1', text: 'On the Ender 3?' },
    { kind: 'card' as const, id: 'card:srf_1', surfaceId: 'srf_1' },
  ];
  assert.deepEqual(
    mergeHistory(history, live).map(i => i.id),
    ['msg_1', 'asm_1', 'card:srf_1'],
  );
});

test('notices_offer_one_fix_each', () => {
  assert.equal(assistantNotice({ available: null }), null);
  assert.equal(assistantNotice({ available: true }), null);
  const off = assistantNotice(statusOf({ available: false, reason: 'turned_off', provider: 'none', message: 'The Assistant is off.' }));
  assert.deepEqual(off, { fix: 'off', message: 'The Assistant is off.' });
  assert.equal(assistantNotice({ available: false, reason: 'no_api_key', provider: 'anthropic' })?.fix, 'enter_key');
  assert.equal(assistantNotice({ available: false, reason: 'no_api_key' })?.fix, 'enter_key');
  // An OpenAI-compatible key belongs to its address: entered in Settings.
  assert.equal(assistantNotice({ available: false, reason: 'no_api_key', provider: 'openai_compatible' })?.fix, 'settings');
  const capped = assistantNotice({ available: false, reason: 'usage_cap_reached' });
  assert.deepEqual(capped, { fix: 'settings', message: "This month's limit is reached." });
});
