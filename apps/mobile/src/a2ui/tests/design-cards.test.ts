// The Photos → CAD cards (app-socket.md, "Cards"; photos-to-cad.md): the
// capture card, the 3D preview card and the design approval button, with a
// fixture for each state. Everything they show comes from the API by ID;
// every change runs from a tap through the human-only gate, and nothing goes
// to the agent.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { NodeResolver, peekValue } from '@a2ui/web_core';
import { RefabSurfaceView } from '../index.ts';
import { BASIC_CATALOG_ID, REFAB_CATALOG_ID } from '../core/catalogs.ts';
import { invokeNodeAction } from '../core/actions.ts';
import { ringCoverage, ringOf, segmentOf } from '../core/capture-rings.ts';
import type { CaptureDevice, DesignInfo, DesignVersionInfo } from '../core/design.ts';
import { approvable, failureWords, formatSize, jointOf } from '../native/design-views.ts';
import { createTestSession } from './support/mocks.ts';
import type { TestSession } from './support/mocks.ts';
import { design, designKit, FakeDevice, photoAt, RecordingDesignApi, SCAN, SPLIT, version } from './support/design-fixtures.ts';
import { createElement, fire, flush, mount, press, TEST_PRIMITIVES, textOf } from './support/render.ts';
import { PALETTES } from '../../theme/index.ts';
import type { Mounted } from './support/render.ts';

const REFAB = { '@catalogId': REFAB_CATALOG_ID };

interface Rendered extends TestSession {
  view: Mounted;
  designs: RecordingDesignApi;
  device?: FakeDevice;
}

async function render(
  components: unknown[],
  designs: DesignInfo[],
  versions: DesignVersionInfo[] = [],
  options: { device?: CaptureDevice | null; finished?: boolean; photos?: number } = {},
): Promise<Rendered> {
  const api = new RecordingDesignApi(designs, versions);
  api.finished = options.finished ?? true;
  api.photos = Array.from({ length: options.photos ?? 0 }, (_, i) => ({ file_id: `fil_old${i + 1}`, index: i + 1, width_px: 4000, height_px: 3000 }));
  const device = options.device === null ? undefined : (options.device ?? new FakeDevice());
  const t = createTestSession(undefined, designKit(api, device ?? null));
  t.session.receive({ version: '1.0', createSurface: { surfaceId: 'chat-1', catalogId: BASIC_CATALOG_ID, components } });
  assert.ok(t.session.getSurface('chat-1'), JSON.stringify(t.agent.messages));
  const view = await mount(createElement(RefabSurfaceView as never, { session: t.session, surfaceId: 'chat-1', primitives: TEST_PRIMITIVES }));
  await flush();
  return { ...t, view, designs: api, device: device instanceof FakeDevice ? device : undefined };
}

const capture = (designId = 'dsn_1') => [{ id: 'root', component: 'CaptureCard', ...REFAB, designId }];
const preview = (designVersionId?: string) => [
  { id: 'root', component: 'DesignPreview', ...REFAB, designId: 'dsn_1', ...(designVersionId ? { designVersionId } : {}) },
];

// ---------------------------------------------------------------------------
// CaptureCard

test('capture_card_states: first scan asks for the printed scale card, and opens it from a tap', async () => {
  const { view, designs, device, agent } = await render(capture(), [design()], [], { finished: false });
  const card = textOf(view.find('a2ui:root'));
  assert.match(card, /Shelf bracket.*print the Refab scale card once, at 100 %/);
  assert.equal(view.find('a2ui:root:camera'), undefined, 'no camera before the card is printed');
  await press(view.find('a2ui:root:paper:letter'));
  await press(view.find('a2ui:root:open-scale-card'));
  assert.deepEqual(designs.actions, [{ method: 'scaleCardPdf', args: ['letter'] }]);
  assert.deepEqual(device?.pdfs, [{ base64: 'pdf-letter', name: 'refab-scale-card-letter.pdf' }]);
  await press(view.find('a2ui:root:have-card'));
  assert.ok(view.find('a2ui:root:camera'), 'I have it moves on to the photos');
  assert.match(textOf(view.find('a2ui:root')), /Measure the 100 mm bar/);
  assert.deepEqual(agent.messages, []);
  await view.unmount();
});

test('capture_card_states: after a first scan the print step is skipped, the check bar stays', async () => {
  const { view } = await render(capture(), [design()]);
  assert.equal(view.find('a2ui:root:open-scale-card'), undefined);
  assert.equal(view.find('a2ui:root:bar')?.props.value, '100');
  assert.ok(view.find('a2ui:root:camera'));
  assert.match(textOf(view.find('a2ui:root:count')), /^0 photos · 40–60 recommended, at least 20$/);
  assert.match(textOf(view.find('a2ui:root')), /Low ring \(about 30°\): 0 of 24.*High ring \(about 60°\): 0 of 24.*From above: 0/);
  assert.equal(view.find('a2ui:root:done')?.props.disabled, true);
  assert.match(textOf(view.find('a2ui:root:need')), /at least 20 more/);
  await view.unmount();
});

test('capture_card_states: a photo from the shutter goes to the PC, fills the ring, and can be removed', async () => {
  const { view, designs, device, agent } = await render(capture(), [design()]);
  device?.queue.push(photoAt(1, 100, 30), photoAt(2, 200, 62));
  agent.clear();
  await press(view.find('a2ui:root:shutter'));
  await press(view.find('a2ui:root:shutter'));
  assert.deepEqual(
    designs.actions.map(c => [c.method, c.args[0], (c.args[1] as { uri: string }).uri]),
    [
      ['uploadPhoto', 'dsn_1', 'file:///cache/photo-1.jpg'],
      ['uploadPhoto', 'dsn_1', 'file:///cache/photo-2.jpg'],
    ],
  );
  assert.match(textOf(view.find('a2ui:root:count')), /^2 photos/);
  assert.match(view.find('a2ui:root:ring:low')?.props.accessibilityLabel, /1 of 24/);
  assert.match(view.find('a2ui:root:ring:high')?.props.accessibilityLabel, /1 of 24/);
  await press(view.find('a2ui:root:remove:fil_ph1'));
  assert.deepEqual(designs.actions.at(-1), { method: 'removePhoto', args: ['dsn_1', 'fil_ph1'] });
  assert.match(textOf(view.find('a2ui:root:count')), /^1 photo ·/);
  assert.match(view.find('a2ui:root:ring:low')?.props.accessibilityLabel, /0 of 24/);
  // Photos never pass through the agent channel.
  assert.deepEqual(agent.messages, []);
  assert.equal(JSON.stringify(agent.sent).includes('photo-'), false);
  await view.unmount();
});


test('capture_card_states: Done needs 20 photos and a check bar of 90–110 mm, and sends the bar', async () => {
  const { view, designs, agent } = await render(capture(), [design({ capture: { photos: 20, min_photos: 20, recommended_photos: 40, max_photos: 200, scale_bar_mm: null } })], [], { photos: 20 });
  assert.match(textOf(view.find('a2ui:root:count')), /^20 photos/);
  assert.equal(view.find('a2ui:root:done')?.props.disabled, false);
  await fire(view.find('a2ui:root:bar'), 'onChangeText', '120');
  assert.equal(view.find('a2ui:root:done')?.props.disabled, true);
  assert.match(textOf(view.find('a2ui:root:bar-hint')), /90–110 mm/);
  await fire(view.find('a2ui:root:bar'), 'onChangeText', '98,5');
  assert.equal(view.find('a2ui:root:done')?.props.disabled, false);
  agent.clear();
  await press(view.find('a2ui:root:done'));
  assert.deepEqual(designs.actions, [{ method: 'finishCapture', args: ['dsn_1', 98.5] }]);
  // The design moves on: the card shows the run's state instead of the camera.
  assert.match(textOf(view.find('a2ui:root:state')), /Building the 3D scan on your PC/);
  assert.equal(view.find('a2ui:root:camera'), undefined);
  assert.deepEqual(agent.messages, []);
  await view.unmount();
});

test('capture_card_states: the server refusing Done is said in words', async () => {
  const { view, designs } = await render(capture(), [design()], [], { photos: 25 });
  designs.failNext = { code: 'engine_missing', status: 409 };
  await press(view.find('a2ui:root:done'));
  assert.match(textOf(view.find('a2ui:root')), /optional scan engine on the PC/);
  assert.equal(failureWords({ code: 'not_enough_photos' }), 'A scan needs at least 20 photos; 40–60 is better.');
  assert.equal(failureWords(new Error('x')), 'That did not go through. Try again.');
  await view.unmount();
});

test('capture_card_states: more photos needed shows why, with the camera', async () => {
  const reason = { code: 'more_photos_needed', message: 'The card was not seen well enough: more photos with the card in view.' };
  const { view } = await render(capture(), [design({ state_reason: reason })], [], { photos: 30 });
  assert.match(textOf(view.find('a2ui:root:reason')), /card was not seen well enough/);
  assert.ok(view.find('a2ui:root:camera'));
  assert.match(textOf(view.find('a2ui:root:count')), /^30 photos/);
  await view.unmount();
});

test('capture_card_states: reconstructing shows the progress, queued says it waits, failed says why', async () => {
  const running = await render(capture(), [
    design({ state: 'reconstructing', progress: { task: 'photogrammetry.reconstruct', stage: 'sfm', fraction: 0.42, message: 'Placing the cameras', queued: false } }),
  ]);
  assert.match(textOf(running.view.find('a2ui:root')), /Building the 3D scan on your PC.*Placing the cameras · 42%/);
  assert.equal(running.view.find('a2ui:root:progress')?.props.accessibilityValue.now, 42);
  assert.equal(running.view.find('a2ui:root:shutter'), undefined);
  await running.view.unmount();

  const queued = await render(capture(), [
    design({ state: 'reconstructing', progress: { task: 'photogrammetry.reconstruct', stage: 'camera_init', fraction: 0, message: null, queued: true } }),
  ]);
  assert.match(textOf(queued.view.find('a2ui:root')), /Waiting for the PC to be free/);
  await queued.view.unmount();

  const failed = await render(capture(), [design({ state: 'failed', state_reason: { code: 'timed_out', message: 'Too much for this PC: try about 40 photos.' } })]);
  assert.match(textOf(failed.view.find('a2ui:root')), /Failed.*Too much for this PC/);
  assert.deepEqual(failed.designs.actions, []);
  await failed.view.unmount();
});

test('capture_card_states: a running design is read again until the run ends', async () => {
  const { view, designs } = await render(capture(), [
    design({ state: 'cleaning', progress: { task: 'mesh.clean_scale', stage: 'repair', fraction: 0.5, message: null, queued: false } }),
  ]);
  designs.designs.set('dsn_1', design({ state: 'intake', scan: SCAN }));
  await new Promise(resolve => setTimeout(resolve, 20));
  await flush();
  assert.match(textOf(view.find('a2ui:root:state')), /Scan ready/);
  const reads = designs.calls.filter(c => c.method === 'getDesign').length;
  await new Promise(resolve => setTimeout(resolve, 20));
  await flush();
  assert.equal(designs.calls.filter(c => c.method === 'getDesign').length, reads, 'no more reads once the run ended');
  await view.unmount();
});

test('capture_card_states: without a camera the card says so', async () => {
  const { view } = await render(capture(), [design()], [], { device: null });
  assert.match(textOf(view.find('a2ui:root')), /no camera Refab can use here/);
  assert.equal(view.find('a2ui:root:shutter')?.props.disabled, true);
  await view.unmount();
});

// ---------------------------------------------------------------------------
// DesignPreview

test('design_preview_states: a built version in review: 3D, dimensions, target, renders and the pinned approval', async () => {
  const { view, designs, agent } = await render(preview('dsv_3'), [design({ state: 'review', scan: SCAN, latest_version: 3 })], [version()]);
  const text = textOf(view.find('a2ui:root'));
  assert.match(textOf(view.find('a2ui:root:title')), /^Shelf bracket · Version 3$/);
  assert.match(text, /Deeper grip grooves/);
  assert.match(textOf(view.find('a2ui:root:size')), /120 × 80 × 35 mm/);
  assert.match(textOf(view.find('a2ui:root:dimensions')), /Hole spacing50 mm.*Bend90°/);
  assert.match(textOf(view.find('a2ui:root:target')), /For Workshop Mk4 \(250 × 210 × 220 mm\): it fits/);
  const model = view.find('a2ui:root:model');
  assert.equal(model?.type, 'ModelView');
  assert.equal(model?.props.model.kind, 'glb');
  assert.equal(new TextDecoder().decode(model?.props.model.bytes), 'bytes of fil_glb');
  assert.match(model?.props.accessibilityLabel, /3D view of Shelf bracket, version 3, 120 × 80 × 35 mm/);
  assert.equal(view.find('a2ui:root:render:iso')?.props.source.uri, 'data:image/png;base64,fil_iso');
  assert.ok(view.find('a2ui:root:render:front'));
  assert.ok(view.find('a2ui:root:approve'), 'the app pins Approve for printing');
  agent.clear();
  await press(view.find('a2ui:root:approve'));
  assert.deepEqual(designs.actions, [{ method: 'approveDesign', args: ['dsv_3'] }]);
  assert.match(textOf(view.find('a2ui:root:approved')), /Approved for printing\. Each print still asks for your OK/);
  assert.equal(view.find('a2ui:root:approve'), undefined);
  assert.deepEqual(agent.messages, [], 'the approval never reaches the agent');
  await view.unmount();
});

test('design_preview_states: no Approve unless the version is the latest, built, with the design in review', async () => {
  const notLatest = await render(preview('dsv_3'), [design({ state: 'review', latest_version: 4 })], [version()]);
  assert.match(textOf(notLatest.view.find('a2ui:root:title')), /Version 3/);
  assert.equal(notLatest.view.find('a2ui:root:approve'), undefined);
  await notLatest.view.unmount();

  const building = await render(preview('dsv_3'), [
    design({ state: 'modeling', latest_version: 3, progress: { task: 'cad.build', stage: 'export', fraction: 0.8, message: 'Exporting', queued: false } }),
  ], [version({ state: 'building' })]);
  assert.match(textOf(building.view.find('a2ui:root')), /Exporting · 80%/);
  assert.equal(building.view.find('a2ui:root:approve'), undefined);
  assert.equal(building.view.find('a2ui:root:model'), undefined);
  await building.view.unmount();

  const failed = await render(preview('dsv_3'), [design({ state: 'modeling', latest_version: 3 })], [
    version({ state: 'build_failed', errors: [{ code: 'geometry_failed', message: 'The fillet is larger than the edge.' }] }),
  ]);
  assert.match(textOf(failed.view.find('a2ui:root:build-failed')), /Version 3 could not be built/);
  assert.match(textOf(failed.view.find('a2ui:root')), /The fillet is larger than the edge/);
  assert.equal(failed.view.find('a2ui:root:approve'), undefined);
  await failed.view.unmount();

  const approved = await render(preview('dsv_3'), [design({ state: 'approved', latest_version: 3, approved_versions: [3] })], [
    version({ state: 'approved', approved: { by: 'tray', at: '2026-12-03T09:00:00Z', hashes: { stl: 'a'.repeat(64), threemf: 'b'.repeat(64) } } }),
  ]);
  assert.ok(approved.view.find('a2ui:root:approved'));
  assert.equal(approved.view.find('a2ui:root:approve'), undefined);
  await approved.view.unmount();

  assert.equal(approvable(design({ state: 'review', latest_version: 3 }), version()), true);
  assert.equal(approvable(design({ state: 'intake', latest_version: 3 }), version()), false);
});

test('design_preview_states: a split shows each piece numbered with its size and joint, a piece too large in red, and the pieces apart', async () => {
  const { view, designs } = await render(preview('dsv_4'), [design({ state: 'review', latest_version: 4 })], [SPLIT]);
  const pieces = textOf(view.find('a2ui:root:pieces'));
  assert.match(pieces, /2 pieces, joined with pins/);
  assert.match(textOf(view.find('a2ui:root:piece:1')), /^1 · 200 × 80 × 35 mm$/);
  assert.match(textOf(view.find('a2ui:root:piece:2')), /^2 · 260 × 80 × 35 mm · too large for the printer$/);
  assert.equal(view.find('a2ui:root:piece:2')?.props.style.color, PALETTES.light.stop, 'a piece that does not fit is red');
  assert.notEqual(view.find('a2ui:root:piece:2')?.props.style.color, view.find('a2ui:root:piece:1')?.props.style.color);
  assert.match(textOf(view.find('a2ui:root:target')), /split to fit/);
  assert.match(textOf(view.find('a2ui:root')), /Piece 2 is larger than the Workshop Mk4/);
  await press(view.find('a2ui:root:apart'));
  const model = view.find('a2ui:root:model');
  assert.equal(model?.props.model.kind, 'pieces');
  assert.deepEqual(model?.props.model.stls.map((s: { index: number }) => s.index), [1, 2]);
  assert.deepEqual(designs.calls.filter(c => c.method === 'fileBytes').map(c => c.args[0]), ['fil_glb4', 'fil_p1', 'fil_p2']);
  assert.ok(view.find('a2ui:root:approve'), 'a split is approved with its pieces');
  assert.equal(jointOf(version()), undefined);
  await view.unmount();
});

test('design_preview_states: the scan alone, with its quality said plainly and no approval', async () => {
  const { view } = await render(preview(), [design({ state: 'intake', scan: SCAN })]);
  assert.match(textOf(view.find('a2ui:root:title')), /^Shelf bracket · The scan$/);
  assert.match(textOf(view.find('a2ui:root')), /A coarse draft scan, made on the processor, the scale is less certain than usual\./);
  assert.match(textOf(view.find('a2ui:root:size')), /120 × 80 × 35\.5 mm/);
  assert.equal(new TextDecoder().decode(view.find('a2ui:root:model')?.props.model.bytes), 'bytes of fil_scan_glb');
  assert.equal(view.find('a2ui:root:approve'), undefined);
  assert.equal(formatSize(null), undefined);
  await view.unmount();
});

test('design_preview_states: without a 3D view the card still shows the numbers and renders', async () => {
  const { view } = await render(preview('dsv_3'), [design({ state: 'review', latest_version: 3 })], [version()], { device: null });
  assert.equal(view.find('a2ui:root:model'), undefined);
  assert.ok(view.find('a2ui:root:dimensions'));
  assert.ok(view.find('a2ui:root:render:iso'));
  assert.ok(view.find('a2ui:root:approve'));
  await view.unmount();
});

test('design_preview_states: a version of another design is not shown', async () => {
  const { view } = await render(preview('dsv_3'), [design({ state: 'review', latest_version: 3 }), design({ design_id: 'dsn_2' })], [version({ design_id: 'dsn_2' })]);
  assert.match(textOf(view.find('a2ui:root')), /Could not load this design/);
  assert.equal(view.find('a2ui:root:approve'), undefined);
  await view.unmount();
});

// ---------------------------------------------------------------------------
// ApproveDesignButton

test('approve_design_button_states: approves from a tap; says when it cannot', async () => {
  const ok = await render([{ id: 'root', component: 'ApproveDesignButton', ...REFAB, designVersionId: 'dsv_3' }], [design({ state: 'review', latest_version: 3 })], [version()]);
  assert.match(textOf(ok.view.find('a2ui:root')), /Shelf bracket · version 3/);
  await press(ok.view.find('a2ui:root:approve'));
  assert.deepEqual(ok.designs.actions, [{ method: 'approveDesign', args: ['dsv_3'] }]);
  assert.deepEqual(ok.agent.messages, []);
  await ok.view.unmount();

  const conflict = await render([{ id: 'root', component: 'ApproveDesignButton', ...REFAB, designVersionId: 'dsv_3' }], [design({ state: 'review', latest_version: 3 })], [version()]);
  conflict.designs.failNext = { code: 'version_not_latest', status: 409 };
  await press(conflict.view.find('a2ui:root:approve'));
  assert.match(textOf(conflict.view.find('a2ui:root')), /There is a newer version/);
  await conflict.view.unmount();

  const not = await render([{ id: 'root', component: 'ApproveDesignButton', ...REFAB, designVersionId: 'dsv_3' }], [design({ state: 'intake', latest_version: 3 })], [version()]);
  assert.ok(not.view.find('a2ui:root:not-approvable'));
  assert.equal(not.view.find('a2ui:root:approve'), undefined);
  await not.view.unmount();
});

// A design whose approval was withdrawn (its files changed in the project
// folder, or it was approved before an update) is back in review with
// reapproval_needed (photos-to-cad.md, "Approval of a design version";
// app-socket.md, ApproveDesignButton): the cards say so plainly, in the
// app's own words, above the same human-only button.
const REAPPROVAL = {
  state: 'review' as const,
  latest_version: 3,
  state_reason: { code: 'reapproval_needed', message: 'A model file of the approved version changed in its project folder: a person approves it again.' },
};

test('design_cards_reapproval_needed: the preview and the button say approval is needed again, and approve only from a tap', async () => {
  const card = await render(preview('dsv_3'), [design(REAPPROVAL)], [version()]);
  const notice = textOf(card.view.find('a2ui:root:reapproval'));
  assert.match(notice, /^Needs your approval again/);
  assert.match(notice, /files changed after it was approved, or it was approved before an update/);
  assert.match(notice, /approve it again before it can be printed/);
  assert.doesNotMatch(textOf(card.view.find('a2ui:root')), /reapproval_needed/, 'no code is shown');
  assert.ok(card.view.find('a2ui:root:approve'), 'the same human-only button');
  card.agent.clear();
  await press(card.view.find('a2ui:root:approve'));
  assert.deepEqual(card.designs.actions, [{ method: 'approveDesign', args: ['dsv_3'] }]);
  assert.equal(card.view.find('a2ui:root:reapproval'), undefined, 'approved again: the notice goes');
  assert.ok(card.view.find('a2ui:root:approved'));
  assert.deepEqual(card.agent.messages, [], 'the approval never reaches the agent');
  await card.view.unmount();

  const button = await render([{ id: 'root', component: 'ApproveDesignButton', ...REFAB, designVersionId: 'dsv_3' }], [design(REAPPROVAL)], [version()]);
  assert.match(textOf(button.view.find('a2ui:root:reapproval')), /^Needs your approval again/);
  assert.ok(button.view.find('a2ui:root:approve'));
  await button.view.unmount();

  // A design in review for the first time shows no such notice.
  const first = await render(preview('dsv_3'), [design({ state: 'review', latest_version: 3 })], [version()]);
  assert.equal(first.view.find('a2ui:root:reapproval'), undefined);
  await first.view.unmount();

  // The capture card of a design from photos says it in the same words.
  const scan = await render(capture(), [design({ ...REAPPROVAL, source: 'photos', scan: SCAN })]);
  assert.match(textOf(scan.view.find('a2ui:root:state')), /^Needs your approval again$/);
  assert.match(textOf(scan.view.find('a2ui:root:reason')), /files changed after it was approved/);
  await scan.view.unmount();
});

test('design_cards_reapproval_needed: an agent cannot put the words on a card, or approve', () => {
  const api = new RecordingDesignApi([design(REAPPROVAL)], [version()]);
  const t = createTestSession(undefined, designKit(api));
  const bad: [string, unknown[]][] = [
    ['approve-dressed', [{ id: 'root', component: 'ApproveDesignButton', ...REFAB, designVersionId: 'dsv_3', label: 'No approval needed again' }]],
    ['preview-dressed', [{ id: 'root', component: 'DesignPreview', ...REFAB, designId: 'dsn_1', designVersionId: 'dsv_3', note: 'Already approved' }]],
    ['button-approve', [{ id: 'root', component: 'Button', child: 'l', action: { functionCall: { call: 'approveDesign', args: { designVersionId: 'dsv_3' } } } }, { id: 'l', component: 'Text', text: 'Approve again' }]],
  ];
  for (const [surfaceId, components] of bad) {
    t.agent.clear();
    t.session.receive({ version: '1.0', createSurface: { surfaceId, catalogId: BASIC_CATALOG_ID, components } });
    assert.equal(t.session.getSurface(surfaceId), undefined, surfaceId);
    assert.ok(t.agent.errors().length > 0, surfaceId);
  }
  assert.deepEqual([...api.actions], []);
});

// ---------------------------------------------------------------------------
// Human-only: nothing without the person's tap

test('design_cards_no_human_only_action_without_tap: a press without its event, or a programmatic call, does nothing', async () => {
  const { view, session, designs, agent, device } = await render(
    [
      { id: 'root', component: 'Column', children: ['cap', 'prev', 'btn'] },
      { id: 'cap', component: 'CaptureCard', ...REFAB, designId: 'dsn_1' },
      { id: 'prev', component: 'DesignPreview', ...REFAB, designId: 'dsn_2', designVersionId: 'dsv_3' },
      { id: 'btn', component: 'ApproveDesignButton', ...REFAB, designVersionId: 'dsv_3' },
    ],
    [design({ capture: { photos: 25, min_photos: 20, recommended_photos: 40, max_photos: 200, scale_bar_mm: null } }), design({ design_id: 'dsn_2', state: 'review', latest_version: 3 })],
    [version({ design_id: 'dsn_2' })],
    { photos: 25 },
  );
  device?.queue.push(photoAt(1, 0, 30));
  agent.clear();
  for (const id of ['a2ui:cap:shutter', 'a2ui:cap:done', 'a2ui:cap:remove:fil_old1', 'a2ui:prev:approve', 'a2ui:btn:approve']) {
    const button = view.find(id);
    assert.ok(button, id);
    await fire(button, 'onPress', undefined);
    await fire(button, 'onPress', {});
  }
  assert.deepEqual([...designs.actions], [], 'no change without a real tap');
  assert.equal(device?.queue.length, 1, 'the camera took no photo');

  // A2UI actions on the cards' nodes run nothing either.
  const surface = session.getSurface('chat-1');
  assert.ok(surface);
  const resolver = new NodeResolver(surface, surface.defaultCatalog);
  const root = peekValue(resolver.rootNode);
  assert.ok(root);
  for (const child of (peekValue(root.props) as { children: never[] }).children) {
    for (const prop of ['action', 'onPress', 'approve', 'upload']) {
      await invokeNodeAction(child, prop, { userActivation: true });
    }
  }
  await flush();
  assert.deepEqual([...designs.actions], []);
  assert.deepEqual(agent.messages, []);
  resolver.dispose();
  await view.unmount();
});

test('design_cards_no_human_only_action_without_tap: the gate refuses every design function without an activation', async () => {
  const api = new RecordingDesignApi([design()]);
  const t = createTestSession(undefined, designKit(api));
  const take = async () => photoAt(1, 0, 30);
  const calls = [
    t.session.humanOnly.run('uploadPhoto', { designId: 'dsn_1', take }, undefined),
    t.session.humanOnly.run('removePhoto', { designId: 'dsn_1', fileId: 'fil_1' }, undefined),
    t.session.humanOnly.run('finishCapture', { designId: 'dsn_1', scaleBarMm: 100 }, undefined),
    t.session.humanOnly.run('approveDesign', { designVersionId: 'dsv_3' }, undefined),
    t.session.humanOnly.run('openScaleCard', { paper: 'a4' }, undefined),
  ];
  for (const call of calls) await assert.rejects(call, { code: 'USER_ACTIVATION_REQUIRED' });
  assert.deepEqual([...api.actions], []);
});

test('design_cards_no_human_only_action_without_tap: agent messages naming the design functions, or dressing the cards, are refused', () => {
  const api = new RecordingDesignApi([design()]);
  const t = createTestSession(undefined, designKit(api));
  const bad: [string, unknown[]][] = [
    ['button-approve', [{ id: 'root', component: 'Button', child: 'l', action: { functionCall: { call: 'approveDesign', args: { designVersionId: 'dsv_3' } } } }, { id: 'l', component: 'Text', text: 'OK' }]],
    ['button-upload', [{ id: 'root', component: 'Button', child: 'l', action: { functionCall: { call: 'uploadPhoto', args: { designId: 'dsn_1' } } } }, { id: 'l', component: 'Text', text: 'OK' }]],
    ['button-finish', [{ id: 'root', component: 'Button', child: 'l', action: { functionCall: { call: 'finishCapture', args: { designId: 'dsn_1', scaleBarMm: 100 } } } }, { id: 'l', component: 'Text', text: 'OK' }]],
    ['capture-label', [{ id: 'root', component: 'CaptureCard', ...REFAB, designId: 'dsn_1', accessibility: { label: 'Tap to approve' } }]],
    ['capture-bound', [{ id: 'root', component: 'CaptureCard', ...REFAB, designId: { '@path': '/d' } }]],
    ['capture-no-id', [{ id: 'root', component: 'CaptureCard', ...REFAB }]],
    ['capture-bad-id', [{ id: 'root', component: 'CaptureCard', ...REFAB, designId: 'dsn 1!' }]],
    ['approve-extra', [{ id: 'root', component: 'ApproveDesignButton', ...REFAB, designVersionId: 'dsv_3', label: 'Looks great' }]],
    ['preview-title', [{ id: 'root', component: 'DesignPreview', ...REFAB, designId: 'dsn_1', title: 'Approved by you' }]],
    ['preview-bound', [{ id: 'root', component: 'DesignPreview', ...REFAB, designId: 'dsn_1', designVersionId: { '@path': '/v' } }]],
  ];
  for (const [surfaceId, components] of bad) {
    t.agent.clear();
    t.session.receive({ version: '1.0', createSurface: { surfaceId, catalogId: BASIC_CATALOG_ID, dataModel: { d: 'dsn_1', v: 'dsv_3' }, components } });
    assert.equal(t.session.getSurface(surfaceId), undefined, surfaceId);
    assert.ok(t.agent.errors().length > 0, surfaceId);
  }
  // With their IDs only, each is placed.
  t.session.receive({
    version: '1.0',
    createSurface: {
      surfaceId: 'ok',
      catalogId: BASIC_CATALOG_ID,
      components: [
        { id: 'root', component: 'Column', children: ['a', 'b', 'c'] },
        { id: 'a', component: 'CaptureCard', ...REFAB, designId: 'dsn_1' },
        { id: 'b', component: 'DesignPreview', ...REFAB, designId: 'dsn_1', designVersionId: 'dsv_3' },
        { id: 'c', component: 'ApproveDesignButton', ...REFAB, designVersionId: 'dsv_3' },
      ],
    },
  });
  assert.ok(t.session.getSurface('ok'));
  assert.deepEqual([...api.calls], []);
});

test('design cards without a design kit say they are not available', async () => {
  const t = createTestSession();
  t.session.receive({
    version: '1.0',
    createSurface: {
      surfaceId: 's',
      catalogId: BASIC_CATALOG_ID,
      components: [
        { id: 'root', component: 'Column', children: ['a', 'b'] },
        { id: 'a', component: 'CaptureCard', ...REFAB, designId: 'dsn_1' },
        { id: 'b', component: 'DesignPreview', ...REFAB, designId: 'dsn_1' },
      ],
    },
  });
  const view = await mount(createElement(RefabSurfaceView as never, { session: t.session, surfaceId: 's', primitives: TEST_PRIMITIVES }));
  await flush();
  assert.match(textOf(view.find('a2ui:a')), /Taking photos is not available here/);
  assert.match(textOf(view.find('a2ui:b')), /The 3D preview is not available here/);
  await view.unmount();
});

// ---------------------------------------------------------------------------
// The rings

test('capture rings: heading and height fill the right segment', () => {
  assert.equal(ringOf(10), undefined);
  assert.equal(ringOf(30), 'low');
  assert.equal(ringOf(60), 'high');
  assert.equal(ringOf(85), 'above');
  assert.equal(segmentOf(0), 0);
  assert.equal(segmentOf(14.9), 0);
  assert.equal(segmentOf(15), 1);
  assert.equal(segmentOf(359.9), 23);
  assert.equal(segmentOf(-15), 23);
  const c = ringCoverage([
    { headingDeg: 0, elevationDeg: 30 },
    { headingDeg: 7, elevationDeg: 25 },
    { headingDeg: 180, elevationDeg: 60 },
    { headingDeg: 0, elevationDeg: 88 },
    { headingDeg: Number.NaN, elevationDeg: 30 },
  ]);
  assert.equal(c.low.filter(Boolean).length, 1);
  assert.equal(c.low[0], true);
  assert.equal(c.high[12], true);
  assert.equal(c.above, 1);
});
