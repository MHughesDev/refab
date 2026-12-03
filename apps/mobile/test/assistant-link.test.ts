// The app socket's `assistant.status` on the phone (G-05; app-socket.md,
// "Degraded states"): the provider reaches the chat, and every reason the
// PC sends, ADR-0038's `turned_off` and `tools_unsupported` included, has
// its plain sentence.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { AppLink, degradedNotice, type LinkSnapshot } from '../src/assistant/link.ts';
import type { RefabClient } from '../src/api/client.ts';
import type { AssistantUnavailableReason, ServerFrame } from '../src/api/pending.ts';
import type { SocketHandlers } from '../src/api/transport.ts';
import { mountApp } from '../testkit/app.ts';
import { flush, textOf } from '../testkit/render.ts';

/** An AppLink over a socket the test drives. */
function linked(): { link: AppLink; push: (frame: ServerFrame) => void } {
  let handlers: SocketHandlers | undefined;
  const client = {
    openAppSocket: (h: SocketHandlers) => {
      handlers = h;
      return { send: () => undefined, close: () => undefined };
    },
  } as unknown as RefabClient;
  const link = new AppLink({ client, humanOnlyApi: {} as never, openUrl: () => undefined, setTimer: () => 0, clearTimer: () => undefined });
  link.connect();
  handlers?.onOpen();
  return { link, push: frame => handlers?.onMessage(JSON.stringify(frame)) };
}

test('provider_reaches_the_chat', () => {
  const { link, push } = linked();
  push({ type: 'assistant.status', available: true, provider: 'openai_compatible' });
  assert.deepEqual(link.snapshot().assistant, { available: true, reason: undefined, message: undefined, provider: 'openai_compatible' });
  push({
    type: 'assistant.status',
    available: false,
    reason: 'turned_off',
    message: 'The Assistant is off. Turn it on in Settings, or connect Claude or another agent on your PC.',
    provider: 'none',
  });
  const assistant = link.snapshot().assistant;
  assert.equal(assistant.provider, 'none');
  assert.equal(assistant.reason, 'turned_off');
  assert.equal(assistant.available, false);
  link.dispose();
});

const KEEP = 'Printer status, approvals, Stop and the kill switch still work.';

function unavailable(reason: AssistantUnavailableReason): LinkSnapshot {
  return { link: 'open', assistant: { available: false, reason }, chat: [], events: [] };
}

test('turned_off_and_tools_unsupported_show_their_sentences', () => {
  assert.equal(
    degradedNotice(unavailable('turned_off')),
    `The Assistant is off. Turn it on in Settings, or connect Claude or another agent on your PC. ${KEEP}`,
  );
  assert.equal(degradedNotice(unavailable('tools_unsupported')), `This model can't use Refab's tools. Choose another model in Settings. ${KEEP}`);
  // Every reason has its own sentence, none falls back to another's.
  const reasons: AssistantUnavailableReason[] = [
    'turned_off',
    'not_available',
    'suspended_by_kill_switch',
    'no_api_key',
    'usage_cap_reached',
    'tools_unsupported',
    'model_unreachable',
  ];
  const sentences = reasons.map(r => degradedNotice(unavailable(r)));
  assert.equal(new Set(sentences).size, reasons.length);
});

test('tools_unsupported_shows_its_sentence_in_the_chat_when_the_pc_sends_none', async () => {
  const { view, pc } = await mountApp({ paired: true });
  pc.push({ type: 'assistant.status', available: false, reason: 'tools_unsupported', provider: 'openai_compatible' });
  await flush();
  assert.equal(textOf(view.find('degraded')).startsWith("This model can't use Refab's tools. Choose another model in Settings."), true);
  assert.ok(view.find('degraded:settings'), 'the one fix: Assistant settings');
  await view.unmount();
});
