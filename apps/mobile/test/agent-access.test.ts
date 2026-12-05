// W-10 (ADR-0059; app-ui.md, "Settings → Agent access"): the phone's
// human-only card for the one agent access level, Limited or Full. Opening
// Settings only reads; a tap on the other option is the person's own press
// and sends exactly one PUT; the card is the app's own, never an A2UI card.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { act } from 'react';
import { fileURLToPath } from 'node:url';
import { mountApp } from '../testkit/app.ts';
import { FakePc } from '../testkit/fake-pc.ts';
import { flush, press, textOf } from '../testkit/render.ts';
import { AGENT_ACCESS_WORDS } from '../src/ui/AgentAccess.ts';
import { openSettings } from './nav.ts';

const ROOT = fileURLToPath(new URL('..', import.meta.url));

/** Every source file under `dir`, with Windows line ends made plain. */
function sources(dir: string): Array<[string, string]> {
  const out: Array<[string, string]> = [];
  for (const name of readdirSync(dir)) {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) out.push(...sources(path));
    else if (/\.(ts|tsx|json)$/.test(name)) out.push([path, readFileSync(path, 'utf8').replace(/\r\n/g, '\n')]);
  }
  return out;
}

function accessWrites(pc: FakePc): { method: string; path: string; body?: string }[] {
  return pc.requests.filter(r => r.path === '/v1/agents/access' && r.method !== 'GET').map(r => ({ method: r.method, path: r.path, body: r.body }));
}

test('agent_access_card_needs_a_tap', async () => {
  const pc = new FakePc();
  const { view } = await mountApp({ paired: true, pc });
  await openSettings(view);
  await flush();

  // Both options and both sentences; Full (the default) is the one marked.
  const card = view.find('settings:agent-access');
  assert.ok(card, 'the card is in Settings');
  const text = textOf(card);
  for (const words of [AGENT_ACCESS_WORDS.title, 'Limited', 'Full', 'Agents can look, design and prepare prints.', 'Agents can also ask to print and control printers. You still approve every print.']) {
    assert.ok(text.includes(words), `${words} in ${text}`);
  }
  const option = (level: 'limited' | 'full') => view.find(`settings:agent-access:${level}`)!;
  assert.equal(option('full').props.accessibilityState.checked, true);
  assert.equal(option('limited').props.accessibilityState.checked, false);

  // Opening Settings read the level and sent no change.
  assert.ok(pc.requests.some(r => r.method === 'GET' && r.path === '/v1/agents/access'));
  assert.deepEqual(accessWrites(pc), []);

  // A call without a press's event does nothing; the chosen option sends nothing.
  await act(async () => {
    (option('limited').props.onPress as (e: unknown) => void)(undefined);
  });
  await flush();
  await press(option('full'));
  assert.deepEqual(accessWrites(pc), []);

  // A tap on the other option sends exactly one PUT with that level.
  await press(option('limited'));
  assert.deepEqual(accessWrites(pc), [{ method: 'PUT', path: '/v1/agents/access', body: JSON.stringify({ access: 'limited' }) }]);
  assert.equal(pc.agentAccess, 'limited');
  assert.equal(option('limited').props.accessibilityState.checked, true);
  assert.equal(option('full').props.accessibilityState.checked, false);
  // It went with the phone's credential, as every request does.
  const put = pc.requests.find(r => r.method === 'PUT' && r.path === '/v1/agents/access')!;
  assert.match(put.headers.Authorization ?? '', /^Bearer rfp\./);

  // A refusal shows in its own words and the old value stays.
  pc.agentAccessError = { status: 403, body: JSON.stringify({ error: { code: 'human_only', message: 'Only a person can change this.' } }) };
  await press(option('full'));
  assert.equal(accessWrites(pc).length, 2);
  assert.equal(option('limited').props.accessibilityState.checked, true);
  assert.ok(view.find('settings:agent-access:error'), 'the refusal shows');
  await view.unmount();

  // The card is the app's own: nothing in the A2UI renderer, the catalog or
  // the Assistant's code names it or its route.
  for (const dir of ['src/a2ui', 'src/assistant']) {
    for (const [path, src] of sources(join(ROOT, dir))) {
      assert.ok(!src.includes('/v1/agents/access') && !src.includes('AgentAccess') && !src.includes('agent-access'), path);
    }
  }
  const callers = sources(join(ROOT, 'src'))
    .filter(([, src]) => src.includes('setAgentAccess('))
    .map(([path]) => path.slice(join(ROOT, 'src').length + 1).replace(/\\/g, '/'));
  assert.deepEqual(callers.sort(), ['api/client.ts', 'ui/AgentAccess.ts']);
});
