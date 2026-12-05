// The person's project controls in the app (P1-17; app-ui.md, "Projects";
// app-socket.md, "Cards"): ProjectCard's Rename, Archive, Export, Delete and
// each note's Edit and Delete on a project's page, ComputeTierCard in
// Settings, the same cards in the chat, the export and the pictures over the
// pinned connection only, and the design cards with their kit (P1-11).

import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { ReactTestInstance } from 'react-test-renderer';
import { BASIC_CATALOG_ID, REFAB_CATALOG_ID } from '#a2ui';
import type { ExportedFile } from '#a2ui';
import type { PinnedFileDownload, PinnedFileDownloader, PinnedFileResult } from '../src/api/file-download.ts';
import type { PinnedDownload, PinnedDownloadResult } from '../src/capture/downloader.ts';
import type { ComputeStatus } from '@refab/client/api/compute';
import { TransportError } from '../src/api/transport.ts';
import type { PinnedRequest, PinnedResponse } from '../src/api/transport.ts';
import { App } from '../src/ui/App.ts';
import { h } from '../src/ui/kit.ts';
import type { Platform } from '../src/ui/kit.ts';
import { FRAME_ACTIONS } from '../src/ui/parity.ts';
import { HUMAN_ONLY_COMPONENTS } from '../src/a2ui/catalogs/refab-catalog.ts';
import { FakeDevice } from '../src/a2ui/tests/support/design-fixtures.ts';
import { pairedStorage } from '../testkit/app.ts';
import { CREDENTIAL, NOW_S, PC_FINGERPRINT } from '../testkit/fake-pc.ts';
import { createElement, fire, flush, mount, press, TEST_PRIMITIVES, textOf } from '../testkit/render.ts';
import type { Mounted } from '../testkit/render.ts';
import { error, FramePc, KNOB, pid } from './frame-pc.ts';
import { openProject, openSettings } from './nav.ts';
import { readFileSync } from 'node:fs';

function json(status: number, value: unknown): PinnedResponse {
  return { status, body: JSON.stringify(value) };
}

/** The fake PC with the routes the cards change through (projects.md "HTTP API"; photos-to-cad.md "A pinned lower tier"). */
class ProjectsPc extends FramePc {
  compute: ComputeStatus = {
    detecting: false,
    detected_tier: 'cuda',
    pinned_tier: null,
    effective_tier: 'cuda',
    scan_quality: 'full',
    gpu: { vendor: 'nvidia', name: 'GeForce RTX 3060', vram_mb: 12288, cuda_compute_capability: '8.6', driver_cuda_version: '12.4' },
    engine_pack: { installed: true, name: 'refab-scan', version: '3.3.0', build: 'refab' },
  };
  /** Set to refuse a project's deletion. */
  inUse = false;

  override async request(r: PinnedRequest): Promise<PinnedResponse> {
    const url = new URL(r.url);
    const path = url.pathname;
    const project = /^\/v1\/projects\/([^/]+)$/.exec(path);
    const note = /^\/v1\/projects\/([^/]+)\/notes\/([^/]+)$/.exec(path);
    const compute = /^\/v1\/compute(\/pin|\/detect)?$/.exec(path);
    const designs = /^\/v1\/designs\//.test(path);
    const ours = (project && (r.method === 'PATCH' || r.method === 'DELETE')) || note || compute || designs;
    if (!ours) return super.request(r);
    if (this.unreachable) throw new TransportError('unreachable', 'no route to host');
    if (r.fingerprint !== this.certificate) throw new TransportError('certificate_mismatch', 'pin');
    this.requests.push({ method: r.method, path: path + url.search, headers: { ...r.headers }, body: r.body, fingerprint: r.fingerprint });
    if (!this.paired || r.headers.Authorization !== `Bearer ${CREDENTIAL}`) return json(401, { error: { code: 'unauthenticated', message: 'no' } });
    const body = JSON.parse(r.body ?? '{}') as Record<string, unknown>;
    if (compute) {
      if (r.method === 'PUT') {
        const tier = body.tier as ComputeStatus['pinned_tier'];
        this.compute = { ...this.compute, pinned_tier: tier, effective_tier: tier ?? this.compute.detected_tier, scan_quality: tier === null ? 'full' : 'draft' };
      }
      return json(200, { compute: this.compute });
    }
    if (designs) return error(404, 'not_found', 'design');
    const id = (project ?? note)![1];
    const found = this.projects.find(p => p.project_id === id);
    if (!found) return error(404, 'not_found', 'project');
    if (note) {
      if (r.method === 'DELETE') found.notes = found.notes.filter(n => n.note_id !== note[2]);
      else found.notes = found.notes.map(n => (n.note_id === note[2] ? { ...n, text: String(body.text) } : n));
      return json(200, r.method === 'DELETE' ? { deleted: true } : { note: found.notes.find(n => n.note_id === note[2]) });
    }
    if (r.method === 'DELETE') {
      if (this.inUse) return error(409, 'project_in_use', 'a design is being built');
      this.projects = this.projects.filter(p => p !== found);
      return json(200, { deleted: true });
    }
    if (typeof body.name === 'string') found.name = body.name;
    if (body.status === 'archived' || body.status === 'active') found.status = body.status;
    return json(200, { project: found });
  }
}

/** Stands in for the pinned module's bounded downloads, checking the pin and the credential as the module and the server would. */
class FakeDownloader implements PinnedFileDownloader {
  readonly files: PinnedFileDownload[] = [];
  readonly reads: PinnedDownload[] = [];
  private readonly pc: ProjectsPc;
  constructor(pc: ProjectsPc) {
    this.pc = pc;
  }

  private check(r: PinnedDownload): PinnedDownloadResult | undefined {
    if (r.fingerprint !== this.pc.certificate) throw new TransportError('certificate_mismatch', 'pin');
    if (!r.url.startsWith('https://192.168.1.20:47101/')) throw new TransportError('failed', 'not the PC');
    if (r.headers.Authorization !== `Bearer ${CREDENTIAL}`) return { status: 401, body: JSON.stringify({ error: { code: 'unauthenticated', message: 'no' } }), base64: null };
    return undefined;
  }
  async download(r: PinnedDownload): Promise<PinnedDownloadResult> {
    this.reads.push(r);
    return this.check(r) ?? { status: 200, body: '', base64: Buffer.from(`picture of ${new URL(r.url).pathname}`).toString('base64') };
  }
  async downloadToFile(r: PinnedFileDownload): Promise<PinnedFileResult> {
    this.files.push(r);
    const refused = this.check(r);
    if (refused) return { status: refused.status, body: refused.body, uri: null, bytes: 0 };
    return { status: 200, body: '', uri: `file:///data/user/0/org.refab.app/cache/exports/${r.fileName}`, bytes: 48_211 };
  }
}

interface ControlsApp {
  view: Mounted;
  pc: ProjectsPc;
  downloader: FakeDownloader;
  shared: ExportedFile[];
}

/** The app with the phone's pinned downloads, share sheet and camera parts, as platform.ts gives them. */
async function mountControls(options: { share?: boolean } = {}): Promise<ControlsApp> {
  const pc = new ProjectsPc();
  const downloader = new FakeDownloader(pc);
  const shared: ExportedFile[] = [];
  const platform: Platform = {
    primitives: TEST_PRIMITIVES,
    transport: pc,
    storage: await pairedStorage(pc),
    QrScanner: ({ testID }) => h('View' as never, { testID }),
    pickFile: async () => undefined,
    openUrl: () => undefined,
    defaultPhoneName: 'Test phone',
    now: () => NOW_S * 1000,
    refreshMs: 0,
    downloader,
    share: options.share === false ? undefined : async file => void shared.push(file),
    captureDevice: new FakeDevice(),
  };
  const view = await mount(createElement(App as never, { platform }));
  await flush();
  return { view, pc, downloader, shared };
}

const changes = (pc: FramePc): string[] => pc.requests.filter(r => r.method !== 'GET').map(r => `${r.method} ${r.path}${r.body ? ` ${r.body}` : ''}`);

/** The human-only card the page placed around a control, if any. */
function cardOf(i: ReactTestInstance | undefined): string | undefined {
  for (let p = i?.parent ?? null; p; p = p.parent) {
    const id = String(p.props.testID ?? '');
    if (id.startsWith('card:')) return id.split(':')[1];
  }
  return undefined;
}

const base = `project:${KNOB}`;

test('project_controls_need_the_persons_tap (on the project page)', async () => {
  const { view, pc } = await mountControls();
  pc.push({ type: 'assistant.status', available: true });
  await openProject(view, KNOB);
  for (const id of ['rename', 'archive', 'export', 'delete']) assert.equal(cardOf(view.find(`${base}:${id}`)), 'ProjectCard', `${id} is ProjectCard's`);
  assert.equal(cardOf(view.find(`${base}:note:${pid('nte', 'N1')}:edit`)), 'ProjectCard');
  assert.deepEqual(changes(pc), [], 'opening sends nothing');

  // A press without a tap's event sends nothing.
  await press(view.find(`${base}:rename`));
  await fire(view.find(`${base}:rename:name`), 'onChangeText', 'Volume knob');
  const save = view.find(`${base}:rename:save`)?.props.onPress as (e: unknown) => void;
  const { act } = await import('react');
  await act(async () => save({}));
  await flush();
  assert.deepEqual(changes(pc), []);
  await press(view.find(`${base}:rename:save`));
  assert.deepEqual(changes(pc), [`PATCH /v1/projects/${KNOB} {"name":"Volume knob"}`]);
  // The page's title follows.
  assert.match(textOf(view.find('screen:project:screen')), /^Volume knob/);

  // A note's Edit, then its Delete with the question.
  const n2 = `${base}:note:${pid('nte', 'N2')}`;
  await press(view.find(`${n2}:edit`));
  await fire(view.find(`${n2}:text`), 'onChangeText', 'Printed in PETG: 0.2 mm tight.');
  await press(view.find(`${n2}:save`));
  assert.equal(changes(pc).at(-1), `PATCH /v1/projects/${KNOB}/notes/${pid('nte', 'N2')} {"text":"Printed in PETG: 0.2 mm tight."}`);
  assert.equal(textOf(view.find(`${n2}:title`)), 'Printed in PETG: 0.2 mm tight.');
  await press(view.find(`${n2}:delete`));
  assert.equal(textOf(view.find(`${n2}:delete:question`)), 'Delete this note? This cannot be undone.');
  await press(view.find(`${n2}:delete:confirm`));
  assert.equal(changes(pc).at(-1), `DELETE /v1/projects/${KNOB}/notes/${pid('nte', 'N2')}`);
  assert.equal(view.find(n2), undefined);

  // Archive: the page reads it again and takes no new note.
  await press(view.find(`${base}:archive`));
  assert.equal(changes(pc).at(-1), `PATCH /v1/projects/${KNOB} {"status":"archived"}`);
  await flush();
  assert.equal(textOf(view.find(`${base}:archive`)), 'Unarchive');
  assert.equal(view.find(`${base}:note:input`), undefined, 'no new note on an archived project');

  // Nothing of it went over the socket to the Assistant.
  assert.deepEqual(pc.framesFromApp, []);
  await view.unmount();
});

test('delete_asks_naming_what_goes (on the project page)', async () => {
  const { view, pc } = await mountControls();
  await openProject(view, KNOB);
  await press(view.find(`${base}:delete`));
  assert.deepEqual(changes(pc), []);
  assert.equal(
    textOf(view.find(`${base}:delete:question`)),
    'Delete “Amplifier knob”? This deletes its 1 design, 16 files and 2 notes, and its folder on your PC. Finished print jobs keep their history. This cannot be undone.',
  );
  assert.equal(textOf(view.find(`${base}:delete:confirm`)), 'Delete for good');
  assert.equal(textOf(view.find(`${base}:delete:keep`)), 'Keep it');
  pc.inUse = true;
  await press(view.find(`${base}:delete:confirm`));
  assert.match(textOf(view.find(`${base}:status`)), /still in use/);
  pc.inUse = false;
  await press(view.find(`${base}:delete:confirm`));
  assert.deepEqual(changes(pc), [`DELETE /v1/projects/${KNOB}`, `DELETE /v1/projects/${KNOB}`]);
  assert.match(textOf(view.find(`${base}:status`)), /^Deleted/);
  await view.unmount();
});

test('export_downloads_over_the_pinned_connection_only', async () => {
  const { view, pc, downloader, shared } = await mountControls();
  await openProject(view, KNOB);
  const before = pc.requests.length;
  await press(view.find(`${base}:export`));
  // One bounded download from the paired PC, with the pin and the credential; the file goes to the share sheet.
  assert.equal(downloader.files.length, 1);
  const [d] = downloader.files;
  assert.equal(d.url, `https://192.168.1.20:47101/v1/projects/${KNOB}/export`);
  assert.equal(d.fingerprint, PC_FINGERPRINT);
  assert.equal(d.headers.Authorization, `Bearer ${CREDENTIAL}`);
  assert.equal(d.maxBytes, 4 * 1024 ** 3);
  assert.equal(d.fileName, 'Amplifier knob.refab');
  assert.deepEqual(shared, [{ uri: 'file:///data/user/0/org.refab.app/cache/exports/Amplifier knob.refab', name: 'Amplifier knob.refab', bytes: 48_211 }]);
  assert.deepEqual(changes(pc).slice(0), [], 'the export changes nothing on the PC');
  assert.equal(pc.requests.slice(before).filter(r => r.path.includes('/export')).length, 0, 'not through a JSON request');

  // The pictures of photos and renders come the same way, bounded, and only for those roles.
  const pictured = downloader.reads.map(r => new URL(r.url).pathname);
  assert.ok(pictured.length > 0);
  for (const r of downloader.reads) {
    assert.equal(r.fingerprint, PC_FINGERPRINT);
    assert.equal(r.maxBytes, 8 * 1024 * 1024);
    assert.match(new URL(r.url).pathname, /^\/v1\/files\/fil_[^/]+\/content$/);
  }
  assert.ok(pictured.includes(`/v1/files/${pid('fil', 'R1')}/content`), 'the render');
  assert.ok(!pictured.includes(`/v1/files/${pid('fil', 'G1')}/content`), 'never the G-code');
  const pic = view.find(`${base}:file:${pid('fil', 'R1')}:picture`);
  assert.match(String(pic?.props.source?.uri), /^data:image\/png;base64,/);

  // A changed certificate: nothing downloads, nothing is shared.
  pc.certificate = 'ab'.repeat(32);
  await press(view.find(`${base}:export`));
  assert.equal(shared.length, 1);
  assert.match(textOf(view.find(`${base}:status`)), /different certificate/);
  await view.unmount();

  // Where the phone cannot share a file, there is no Export.
  const b = await mountControls({ share: false });
  await openProject(b.view, KNOB);
  assert.ok(b.view.find(`${base}:rename`));
  assert.equal(b.view.find(`${base}:export`), undefined);
  await b.view.unmount();
});

test('parity_rows_for_project_controls_have_a_chat_path', async () => {
  // The spec's rows, no longer planned, name the cards the frame places.
  const spec = readFileSync(new URL('../../../docs/specs/app-ui.md', import.meta.url), 'utf8');
  const rows: [string, string][] = [
    ['Edit or delete a note; rename, archive, export or delete a project', 'ProjectCard'],
    ['Pin a lower scan tier, detect again', 'ComputeTierCard'],
  ];
  for (const [row, card] of rows) {
    const line = spec.split('\n').find(l => l.startsWith(`| ${row} |`));
    assert.ok(line, `app-ui.md has the row "${row}" without a package tag`);
    assert.ok(line.includes(`\`${card}\``), `"${row}" names ${card}`);
    assert.ok(HUMAN_ONLY_COMPONENTS.has(card));
    assert.deepEqual(FRAME_ACTIONS.find(a => a.row === row)?.cards, [card]);
  }

  // The chat path: the Assistant places the same cards, which draw the same controls.
  const { view, pc } = await mountControls();
  pc.push({ type: 'assistant.status', available: true });
  pc.push({
    type: 'assistant.a2ui',
    payload: {
      version: '1.0',
      createSurface: {
        surfaceId: 'proj',
        catalogId: BASIC_CATALOG_ID,
        components: [
          { id: 'root', component: 'Column', children: ['p', 'c'] },
          { id: 'p', component: 'ProjectCard', '@catalogId': REFAB_CATALOG_ID, projectId: KNOB },
          { id: 'c', component: 'ComputeTierCard', '@catalogId': REFAB_CATALOG_ID },
        ],
      },
    },
  });
  await flush();
  const inChat = (suffix: RegExp): boolean => view.findAll(i => suffix.test(String(i.props.testID ?? '')) && typeof i.props.onPress === 'function').length > 0;
  for (const s of [/:rename$/, /:archive$/, /:export$/, /:delete$/, /:note:[^:]+:edit$/, /:note:[^:]+:delete$/, /:pin:cpu$/, /:detect$/]) assert.ok(inChat(s), `the chat card draws ${s}`);
  // Pinning from the chat card is the person's tap, sent as the frame's Settings would.
  const pin = view.findAll(i => /:pin:cpu$/.test(String(i.props.testID ?? '')))[0];
  await press(pin);
  assert.deepEqual(changes(pc), ['PUT /v1/compute/pin {"tier":"cpu"}']);
  assert.deepEqual(pc.framesFromApp.filter(f => f.type === 'a2ui'), [], 'no action went to the Assistant');

  // And the frame's Settings places ComputeTierCard as the scan tier.
  await openSettings(view);
  const tier = view.find('settings:scan-tier');
  assert.ok(tier);
  const detect = tier.findAll(i => /:detect$/.test(String(i.props.testID ?? '')) && typeof i.type === 'string')[0];
  assert.equal(cardOf(detect), 'ComputeTierCard');
  await press(detect);
  assert.equal(changes(pc).at(-1), 'POST /v1/compute/detect {}');
  await view.unmount();
});

test('design_cards_render_with_the_kit', async () => {
  const { view, pc } = await mountControls();
  pc.push({ type: 'assistant.status', available: true });
  pc.push({
    type: 'assistant.a2ui',
    payload: {
      version: '1.0',
      createSurface: { surfaceId: 'scan', catalogId: BASIC_CATALOG_ID, components: [{ id: 'root', component: 'DesignPreview', '@catalogId': REFAB_CATALOG_ID, designId: 'dsn_1' }] },
    },
  });
  await flush();
  assert.doesNotMatch(textOf(view.find('chat')), /not available here/, 'the app gives the design cards their kit');
  assert.ok(pc.requests.some(r => r.method === 'GET' && r.path.startsWith('/v1/designs/dsn_1')), 'the card reads its design over the pinned client');
  // The socket's progress frames go to the open cards (app-socket.md "Progress").
  pc.push({ type: 'design.progress', design_id: 'dsn_1', task: 'photogrammetry.reconstruct', stage: 'sfm', fraction: 0.5, message: 'Placing the cameras', queued: false });
  await flush();
  await view.unmount();
});
