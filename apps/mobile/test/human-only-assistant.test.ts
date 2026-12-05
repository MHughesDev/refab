// The phone's human-only API reaches the Assistant's settings card (M1-32):
// read, the person's Save and Check connection go to the PC over the same
// client, and the card can open Settings → Assistant.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { RefabHumanOnlyApi } from '../src/api/human-only.ts';
import type { RefabClient } from '../src/api/client.ts';

test('assistant_card_reaches_the_pc_through_the_human_only_api', async () => {
  const calls: string[] = [];
  const client = {
    getAssistant: async () => {
      calls.push('get');
      return { version: 1 };
    },
    changeAssistantSettings: async (change: unknown) => {
      calls.push(`change ${JSON.stringify(change)}`);
      return { version: 2 };
    },
    checkAssistantConnection: async () => {
      calls.push('check');
      return { outcome: 'ok' };
    },
  } as unknown as RefabClient;
  let opened = 0;
  const api = new RefabHumanOnlyApi(client, undefined, () => {
    opened += 1;
  });
  assert.ok(api.assistant, 'the card is not "not available here"');
  await api.assistant.getAssistant();
  await api.assistant.changeAssistantSettings({ base_version: 1, proposal_id: 'spr_1' } as never);
  await api.assistant.checkAssistantConnection();
  api.assistant.openAssistantSettings?.();
  assert.deepEqual(calls, ['get', 'change {"base_version":1,"proposal_id":"spr_1"}', 'check']);
  assert.equal(opened, 1);

  // Without a way to open Settings, the card offers none.
  assert.equal(new RefabHumanOnlyApi(client).assistant.openAssistantSettings, undefined);
});
