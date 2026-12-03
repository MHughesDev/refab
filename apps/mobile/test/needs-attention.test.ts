// Projects that need attention and the firewall in the scan tier card (G-06;
// projects.md, "Needs attention"; app-socket.md, ComputeTierCard): the
// Projects screen's plain mark with what to do, the page's words and
// `Try again` (the read is the re-read), the chat's ProjectCard, and the
// firewall's line on ComputeTierCard, read-only.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { BASIC_CATALOG_ID, REFAB_CATALOG_ID } from '#a2ui';
import type { ComputeStatus } from '@refab/client/api/compute';
import type { PinnedRequest, PinnedResponse } from '../src/api/transport.ts';
import { mountApp } from '../testkit/app.ts';
import { CREDENTIAL } from '../testkit/fake-pc.ts';
import { flush, press, textOf } from '../testkit/render.ts';
import type { Mounted } from '../testkit/render.ts';
import { FramePc, KNOB, SHELF } from './frame-pc.ts';
import { openProjects, openSettings } from './nav.ts';

const PROBLEM = "a file's SHA-256 differs from the manifest's";
const WORDS =
  "Refab could not read this project's folder on the PC: a file's SHA-256 differs from the manifest's. Put back what was changed in the folder (or restore it from a backup), then open the project again. Refab also checks it every time it starts.";

/** The fake PC with the compute status (`GET /v1/compute`) and its firewall. */
class AttentionPc extends FramePc {
  compute: ComputeStatus = {
    detecting: false,
    detected_tier: 'cuda',
    pinned_tier: null,
    effective_tier: 'cuda',
    scan_quality: 'full',
    gpu: { vendor: 'nvidia', name: 'GeForce RTX 3060', vram_mb: 12288, cuda_compute_capability: '8.6', driver_cuda_version: '12.4' },
    engine_pack: { installed: true, name: 'refab-scan', version: '3.3.0', build: 'refab' },
    firewall: 'missing',
  };

  override async request(r: PinnedRequest): Promise<PinnedResponse> {
    const url = new URL(r.url);
    if (url.pathname !== '/v1/compute') return super.request(r);
    this.requests.push({ method: r.method, path: url.pathname, headers: { ...r.headers }, body: r.body, fingerprint: r.fingerprint });
    if (r.headers.Authorization !== `Bearer ${CREDENTIAL}`) return { status: 401, body: '{}' };
    return { status: 200, body: JSON.stringify({ compute: this.compute }) };
  }
}

const reads = (pc: FramePc, path: string): number => pc.requests.filter(r => r.method === 'GET' && r.path === path).length;
const writes = (pc: FramePc): string[] => pc.requests.filter(r => r.method !== 'GET').map(r => `${r.method} ${r.path}`);

/** Every text under `testID`, joined. */
function textUnder(view: Mounted, testID: string): string {
  const node = view.find(testID);
  assert.ok(node, `${testID} is shown`);
  return textOf(node);
}

test('projects_screen_marks_needs_attention', async () => {
  const pc = new AttentionPc();
  pc.attention[KNOB] = PROBLEM;
  const { view } = await mountApp({ paired: true, pc });
  await openProjects(view);
  // The marked project: the plain mark in its line, and what to do under it.
  assert.match(textOf(view.find(`projects:${KNOB}:detail`)), /^Needs attention · 1 design/);
  assert.equal(textOf(view.find(`projects:${KNOB}:attention`)), WORDS);
  // The others: no mark.
  assert.doesNotMatch(textOf(view.find(`projects:${SHELF}:detail`)), /Needs attention/);
  assert.equal(view.find(`projects:${SHELF}:attention`), undefined);
  assert.ok(!/prj_|409|project_needs_attention/.test(textUnder(view, 'projects')), 'no ID or code is shown');
  assert.deepEqual(writes(pc), [], 'reading sends nothing');
  await view.unmount();
});

test('project_page_says_what_to_do', async () => {
  const pc = new AttentionPc();
  pc.attention[KNOB] = PROBLEM;
  const { view } = await mountApp({ paired: true, pc });
  await openProjects(view);
  await press(view.find(`projects:${KNOB}`));
  const base = `project:${KNOB}`;
  assert.equal(textOf(view.find(`${base}:attention:mark`)), 'Needs attention');
  assert.equal(textOf(view.find(`${base}:attention:words`)), WORDS);
  // Nothing of the project, and none of its controls.
  assert.equal(view.find(`${base}:summary`), undefined);
  assert.equal(view.find(`${base}:ask`), undefined);
  assert.equal(view.find(`${base}:note`), undefined);
  // `Try again` reads it again; once the folder passes, the page shows it.
  const before = reads(pc, `/v1/projects/${KNOB}`);
  await press(view.find(`${base}:again`));
  assert.equal(reads(pc, `/v1/projects/${KNOB}`), before + 1, 'Try again is one read');
  assert.ok(view.find(`${base}:attention:mark`), 'still refused: still marked');
  delete pc.attention[KNOB];
  await press(view.find(`${base}:again`));
  assert.equal(view.find(`${base}:attention:mark`), undefined);
  assert.ok(view.find(`${base}:summary`), 'the project is shown again');
  assert.deepEqual(writes(pc), [], 'nothing but reads');
  await view.unmount();
});

test('project_card_marks_needs_attention', async () => {
  const pc = new AttentionPc();
  pc.attention[KNOB] = PROBLEM;
  const { view } = await mountApp({ paired: true, pc });
  pc.push({ type: 'assistant.status', available: true });
  pc.push({
    type: 'assistant.a2ui',
    payload: {
      version: '1.0',
      createSurface: {
        surfaceId: 'proj',
        catalogId: BASIC_CATALOG_ID,
        components: [
          { id: 'root', component: 'Column', children: ['p'] },
          { id: 'p', component: 'ProjectCard', '@catalogId': REFAB_CATALOG_ID, projectId: KNOB },
        ],
      },
    },
  });
  await flush();
  const byEnd = (suffix: string) => view.findAll(i => typeof i.type === 'string' && String(i.props.testID ?? '').endsWith(suffix))[0];
  assert.equal(textOf(byEnd(':name')), 'Amplifier knob', 'the name from the refusal');
  assert.equal(textOf(byEnd(':attention')), 'Needs attention');
  assert.equal(textOf(byEnd(':attention:words')), WORDS);
  // None of the project's controls while it needs attention.
  for (const s of [':rename', ':archive', ':export', ':delete']) assert.equal(byEnd(s), undefined, `no ${s}`);
  delete pc.attention[KNOB];
  await press(byEnd(':again'));
  assert.equal(byEnd(':attention'), undefined);
  assert.ok(byEnd(':rename'), 'the project and its controls are back');
  assert.deepEqual(writes(pc), []);
  assert.deepEqual(pc.framesFromApp.filter(f => f.type === 'a2ui'), [], 'nothing went to the Assistant');
  await view.unmount();
});

test('compute_tier_card_shows_the_firewall_line', async () => {
  const pc = new AttentionPc();
  const { view } = await mountApp({ paired: true, pc });
  await openSettings(view);
  const firewall = () => view.find('settings:scan-tier')?.findAll(i => typeof i.type === 'string' && /:firewall$/.test(String(i.props.testID ?? '')))[0];
  assert.equal(
    textOf(firewall()),
    "Windows Firewall's rule for phones is missing, so phones may not connect. Fix it in the Refab app on the PC: Home › This PC.",
  );
  await view.unmount();

  for (const [state, words] of [
    ['ok', 'Windows Firewall lets phones in on your private network.'],
    ['unknown', undefined],
  ] as const) {
    const other = new AttentionPc();
    other.compute = { ...other.compute, firewall: state };
    const app = await mountApp({ paired: true, pc: other });
    await openSettings(app.view);
    const line = app.view.find('settings:scan-tier')?.findAll(i => typeof i.type === 'string' && /:firewall$/.test(String(i.props.testID ?? '')))[0];
    if (words) assert.equal(textOf(line), words);
    else assert.equal(line, undefined, 'unknown shows no line');
    // Read-only: nothing here changes the firewall.
    assert.deepEqual(writes(other), []);
    await app.view.unmount();
  }
});
