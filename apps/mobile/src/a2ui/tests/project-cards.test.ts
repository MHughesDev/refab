// The project cards and the scan tier card (app-socket.md, "Cards";
// projects.md; photos-to-cad.md, "A pinned lower tier"): ProjectCard,
// ProjectImportCard and ComputeTierCard read everything from the API by ID,
// and every change runs only from a person's press through the human-only
// gate, with a name or a note's text typed in the card. Nothing goes to the
// agent. Also: the socket's design.progress frames move the open design cards.

import { test } from 'node:test';
import { act } from 'react';
import assert from 'node:assert/strict';
import type { ComputeStatus, PinnedTier } from '@refab/client/api/compute';
import type { Project } from '@refab/client/api/projects';
import { RefabSurfaceView } from '../index.ts';
import { HUMAN_ONLY_FUNCTIONS } from '../catalogs/refab-catalog.ts';
import { BASIC_CATALOG_ID, REFAB_CATALOG_ID } from '../core/catalogs.ts';
import { DesignProgressHub } from '../core/design.ts';
import { RefabA2uiSession } from '../core/session.ts';
import { HumanOnlyActivationError, HumanOnlyGate, userActivationFromPress } from '../core/human-only.ts';
import type { HumanOnlyCalls, HumanOnlyFunctionName } from '../core/human-only.ts';
import { exportFileName } from '../core/project.ts';
import type { ComputeApi, ComputeKit, ExportedFile, ProjectApi, ProjectKit, UploadedFileInfo } from '../core/project.ts';
import { deleteQuestion, projectFailureWords } from '../native/project-views.ts';
import { createTestSession, RecordingHumanOnlyApi } from './support/mocks.ts';
import type { ApiCall, TestSession } from './support/mocks.ts';
import { design, designKit, RecordingDesignApi } from './support/design-fixtures.ts';
import { createElement, fire, flush, mount, press, TEST_PRIMITIVES, textOf } from './support/render.ts';
import type { Mounted } from './support/render.ts';

const REFAB = { '@catalogId': REFAB_CATALOG_ID };
const NOW = Date.parse('2026-12-03T12:00:00Z');

function knob(over: Partial<Project> = {}): Project {
  const at = (agoS: number): string => new Date(NOW - agoS * 1000).toISOString();
  const file = (n: number, role: Project['files'][number]['role'], path: string, from: Project['files'][number]['from']['kind'] = 'design_version') => ({
    file_id: `fil_${n}`,
    role,
    path,
    sha256: '0'.repeat(64),
    bytes: 1000,
    media_type: 'application/octet-stream',
    created_by: { kind: 'system' as const, id: null },
    created_at: at(100),
    from: { kind: from, design_id: 'dsn_1', version: from === 'capture' ? null : 1, job_id: null },
  });
  return {
    schema_version: 1,
    project_id: 'prj_1',
    name: 'Amplifier knob',
    status: 'active',
    created_at: at(9000),
    updated_at: at(1800),
    imported_from: null,
    designs: [
      {
        design_id: 'dsn_1',
        name: 'Control knob',
        source: 'photos',
        state: 'review',
        versions: [
          { version: 1, version_id: 'dsv_1', state: 'built', change_summary: 'First version', document: 'cad/dsn_1/v1/design.json', created_by: { kind: 'agent', id: 'agt_1' }, created_at: at(5000), approved: null },
        ],
      },
    ],
    files: [file(1, 'photo', 'photos/dsn_1/0001.jpg', 'capture'), file(2, 'photo', 'photos/dsn_1/0002.jpg', 'capture'), file(3, 'model', 'models/dsn_1/v1/part.stl')],
    jobs: [
      { job_id: 'job_1', name: 'Control knob v1', printer_id: 'prn_1', printer_name: 'Ender 3', state: 'completed', design_id: 'dsn_1', version: 1, piece: null, gcode_file_id: null, created_at: at(3000), updated_at: at(1800) },
    ],
    notes: [
      { note_id: 'nte_1', author: { kind: 'agent', id: 'agt_1', name: 'Refab Assistant' }, text: 'The shaft is a 6 mm D-shaft.', imported: false, created_at: at(6000), updated_at: at(6000) },
      { note_id: 'nte_2', author: { kind: 'person', id: 'phone:pho_1', name: 'Pixel 8' }, text: 'Printed in PETG.', imported: false, created_at: at(1800), updated_at: at(1800) },
    ],
    bytes_total: 2_500_000,
    ...over,
  };
}

const CHANGES = ['renameProject', 'setProjectArchived', 'deleteProject', 'editProjectNote', 'deleteProjectNote', 'importProject', 'exportProject', 'setComputePin', 'detectCompute'];

class RecordingProjectApi implements ProjectApi, ComputeApi {
  readonly calls: ApiCall[] = [];
  readonly projects = new Map<string, Project>();
  readonly shared: ExportedFile[] = [];
  compute: ComputeStatus = {
    detecting: false,
    detected_tier: 'cuda',
    pinned_tier: null,
    effective_tier: 'cuda',
    scan_quality: 'full',
    gpu: { vendor: 'nvidia', name: 'GeForce RTX 3060', vram_mb: 12288, cuda_compute_capability: '8.6', driver_cuda_version: '12.4' },
    engine_pack: { installed: true, name: 'refab-scan', version: '3.3.0', build: 'refab' },
  };
  failNext?: { code: string; status: number; message?: string };

  constructor(projects: Project[] = [knob()]) {
    for (const p of projects) this.projects.set(p.project_id, p);
  }

  get actions(): ApiCall[] {
    return this.calls.filter(c => CHANGES.includes(c.method));
  }

  private record(method: string, ...args: unknown[]): void {
    this.calls.push({ method, args });
    if (CHANGES.includes(method) && this.failNext) {
      const f = this.failNext;
      this.failNext = undefined;
      throw Object.assign(new Error(f.message ?? f.code), { code: f.code, status: f.status, name: 'RefabApiError' });
    }
  }

  private project(id: string): Project {
    const p = this.projects.get(id);
    if (!p) throw Object.assign(new Error('not found'), { code: 'not_found', status: 404 });
    return p;
  }

  async getProject(id: string): Promise<Project> {
    this.record('getProject', id);
    return this.project(id);
  }
  async getUploadedFile(id: string): Promise<UploadedFileInfo> {
    this.record('getUploadedFile', id);
    return { file_id: id, name: 'knob-from-work.refab', size_bytes: 2_400_000 };
  }
  async pictureUri(id: string): Promise<string> {
    this.record('pictureUri', id);
    return `data:image/jpeg;base64,${id}`;
  }
  async renameProject(id: string, name: string): Promise<void> {
    this.record('renameProject', id, name);
    this.projects.set(id, { ...this.project(id), name });
  }
  async setProjectArchived(id: string, archived: boolean): Promise<void> {
    this.record('setProjectArchived', id, archived);
    this.projects.set(id, { ...this.project(id), status: archived ? 'archived' : 'active' });
  }
  async deleteProject(id: string): Promise<void> {
    this.record('deleteProject', id);
    this.projects.delete(id);
  }
  async editProjectNote(id: string, noteId: string, text: string): Promise<void> {
    this.record('editProjectNote', id, noteId, text);
    const p = this.project(id);
    this.projects.set(id, { ...p, notes: p.notes.map(n => (n.note_id === noteId ? { ...n, text } : n)) });
  }
  async deleteProjectNote(id: string, noteId: string): Promise<void> {
    this.record('deleteProjectNote', id, noteId);
    const p = this.project(id);
    this.projects.set(id, { ...p, notes: p.notes.filter(n => n.note_id !== noteId) });
  }
  async importProject(fileId: string): Promise<{ project_id: string; name: string }> {
    this.record('importProject', fileId);
    return { project_id: 'prj_new', name: 'Amplifier knob (imported)' };
  }
  async exportProject(id: string, name: string): Promise<ExportedFile> {
    this.record('exportProject', id, name);
    return { uri: `file:///cache/exports/${exportFileName(name)}`, name: exportFileName(name), bytes: 1234 };
  }
  async getCompute(): Promise<ComputeStatus> {
    this.record('getCompute');
    return this.compute;
  }
  async setComputePin(tier: PinnedTier): Promise<ComputeStatus> {
    this.record('setComputePin', tier);
    const rank = ['cuda', 'other_gpu', 'cpu'];
    const effective = tier && rank.indexOf(tier) > rank.indexOf(this.compute.detected_tier) ? tier : this.compute.detected_tier;
    this.compute = { ...this.compute, pinned_tier: tier, effective_tier: effective, scan_quality: effective === 'cuda' ? 'full' : 'draft' };
    return this.compute;
  }
  async detectCompute(): Promise<ComputeStatus> {
    this.record('detectCompute');
    this.compute = { ...this.compute, detecting: true };
    const done = { ...this.compute, detecting: false };
    setTimeout(() => (this.compute = done), 1);
    return this.compute;
  }
}

interface Rendered extends TestSession {
  view: Mounted;
  projects: RecordingProjectApi;
  changed: (string | undefined)[];
}

async function render(components: unknown[], projects = new RecordingProjectApi(), options: { share?: boolean } = {}): Promise<Rendered> {
  const changed: (string | undefined)[] = [];
  const projectKit: ProjectKit = {
    api: projects,
    share: options.share === false ? undefined : async file => void projects.shared.push(file),
    now: () => NOW,
    onChanged: id => void changed.push(id),
  };
  const compute: ComputeKit = { api: projects, pollMs: 5 };
  const t = createTestSession();
  // The session's gate with the kits, as the app builds it.
  const session = new RefabA2uiSession({ agent: t.agent, humanOnlyApi: t.api, openUrl: () => undefined, locale: 'en-US', projects: projectKit, compute });
  session.receive({ version: '1.0', createSurface: { surfaceId: 'chat-1', catalogId: BASIC_CATALOG_ID, components } });
  assert.ok(session.getSurface('chat-1'), JSON.stringify(t.agent.messages));
  const view = await mount(createElement(RefabSurfaceView as never, { session, surfaceId: 'chat-1', primitives: TEST_PRIMITIVES }));
  await flush();
  return { ...t, session, view, projects, changed };
}

const projectCard = (projectId = 'prj_1') => [{ id: 'root', component: 'ProjectCard', ...REFAB, projectId }];

// ---------------------------------------------------------------------------

test('project_controls_need_the_persons_tap: an agent message cannot name a project or tier function, or dress up the cards', () => {
  const { session, agent } = createTestSession();
  const names = ['renameProject', 'archiveProject', 'exportProject', 'deleteProject', 'editProjectNote', 'deleteProjectNote', 'importProject', 'setComputePin', 'detectCompute'];
  for (const name of names) assert.ok(HUMAN_ONLY_FUNCTIONS.has(name), `${name} is human-only`);
  let n = 0;
  for (const name of names) {
    agent.clear();
    const surfaceId = `s${n++}`;
    session.receive({
      version: '1.0',
      createSurface: {
        surfaceId,
        catalogId: BASIC_CATALOG_ID,
        components: [
          { id: 'root', component: 'Button', child: 'label', action: { functionCall: { call: name, args: { projectId: 'prj_1' } } } },
          { id: 'label', component: 'Text', text: 'Do it' },
        ],
      },
    });
    assert.equal(session.getSurface(surfaceId), undefined, `${name}: not applied`);
    assert.match(JSON.stringify(agent.messages), /VALIDATION_FAILED.*human-only function/, name);
  }
  // The cards carry their IDs only: no label, no name, no note text from the agent.
  for (const card of [
    { component: 'ProjectCard', projectId: 'prj_1', name: 'Rename me to this' },
    { component: 'ProjectCard', projectId: 'prj_1', text: 'A note' },
    { component: 'ProjectImportCard', fileId: 'fil_1', label: 'Import now' },
    { component: 'ComputeTierCard', tier: 'cpu' },
    { component: 'ProjectCard', projectId: { path: '/id' } },
  ]) {
    agent.clear();
    const surfaceId = `s${n++}`;
    session.receive({ version: '1.0', createSurface: { surfaceId, catalogId: BASIC_CATALOG_ID, components: [{ id: 'root', ...REFAB, ...card }] } });
    assert.equal(session.getSurface(surfaceId), undefined, JSON.stringify(card));
    assert.match(JSON.stringify(agent.messages), /HUMAN_ONLY_COMPONENT_PROPERTIES|VALIDATION_FAILED/);
  }
});

test('project_controls_need_the_persons_tap: the gate runs each one only for a fresh tap', async () => {
  const projects = new RecordingProjectApi();
  const gate = new HumanOnlyGate(new RecordingHumanOnlyApi(), Date.now, undefined, {
    projects: { api: projects, share: async f => void projects.shared.push(f) },
    compute: { api: projects },
  });
  const calls: { [N in HumanOnlyFunctionName]?: HumanOnlyCalls[N] } = {
    renameProject: { projectId: 'prj_1', name: 'Knob' },
    archiveProject: { projectId: 'prj_1', archived: true },
    exportProject: { projectId: 'prj_1', name: 'Knob' },
    editProjectNote: { projectId: 'prj_1', noteId: 'nte_1', text: 'x' },
    deleteProjectNote: { projectId: 'prj_1', noteId: 'nte_1' },
    deleteProject: { projectId: 'prj_1' },
    importProject: { fileId: 'fil_1' },
    setComputePin: { tier: 'cpu' },
    detectCompute: {},
  };
  for (const [name, args] of Object.entries(calls) as [HumanOnlyFunctionName, never][]) {
    // No activation, a forged one, and a spent one: refused before any request.
    await assert.rejects(gate.run(name, args, undefined), HumanOnlyActivationError, name);
    await assert.rejects(gate.run(name, args, Object.freeze({ createdAt: Date.now() })), HumanOnlyActivationError, name);
    assert.throws(() => userActivationFromPress({} as never), HumanOnlyActivationError);
    const activation = userActivationFromPress({ nativeEvent: {} });
    await gate.run(name, args, activation);
    await assert.rejects(gate.run(name, args, activation), HumanOnlyActivationError, `${name}: one tap, one call`);
  }
  assert.deepEqual(
    projects.actions.map(c => c.method),
    ['renameProject', 'setProjectArchived', 'exportProject', 'editProjectNote', 'deleteProjectNote', 'deleteProject', 'importProject', 'setComputePin', 'detectCompute'],
  );
  assert.equal(projects.shared.length, 1, 'the export went to the share sheet');
  // The typed values are checked again at the gate.
  const tap = () => userActivationFromPress({ nativeEvent: {} });
  await assert.rejects(gate.run('renameProject', { projectId: 'prj_1', name: '   ' }, tap()), /1–64/);
  await assert.rejects(gate.run('renameProject', { projectId: 'prj_1', name: 'x'.repeat(65) }, tap()), /1–64/);
  await assert.rejects(gate.run('editProjectNote', { projectId: 'prj_1', noteId: 'nte_1', text: '' }, tap()), /1–1000/);
  await assert.rejects(gate.run('setComputePin', { tier: 'cuda' as never }, tap()), /Unknown tier/);
  // Without the kits the cards' functions do nothing.
  const bare = new HumanOnlyGate(new RecordingHumanOnlyApi());
  await assert.rejects(bare.run('deleteProject', { projectId: 'prj_1' }, tap()), /not available/);
});

test('project_controls_need_the_persons_tap: ProjectCard shows the project and changes it only from its buttons', async () => {
  const { view, projects, agent, changed } = await render(projectCard());
  const card = textOf(view.find('a2ui:root'));
  assert.match(card, /^Amplifier knob/);
  assert.match(textOf(view.find('a2ui:root:summary')), /^2\.5 MB · Updated 30 min ago$/);
  assert.match(card, /Control knob · Ready for review.*Version 1 · Built · First version/);
  assert.match(card, /Photos: Photo 1, Photo 2/);
  assert.match(card, /Models: Control knob v1 · STL/);
  assert.match(card, /Control knob v1 · Ender 3 · Done/);
  assert.match(card, /Printed in PETG\..*Pixel 8.*The shaft is a 6 mm D-shaft\..*Refab Assistant/, 'notes newest first');
  assert.doesNotMatch(card, /\b(prj|dsn|dsv|fil|nte|job)_\d/, 'no ID shown');

  // A press without a tap's event does nothing.
  const rename = view.find('a2ui:root:rename');
  await press(rename);
  await fire(view.find('a2ui:root:rename:name'), 'onChangeText', '  Volume knob ');
  const save = view.find('a2ui:root:rename:save');
  const onPress = save?.props.onPress as (e: unknown) => void;
  await act(async () => onPress({}));
  await flush();
  assert.deepEqual([...projects.actions], [], 'no tap, no rename');
  assert.match(textOf(view.find('a2ui:root:status')), /Tap the button/);
  await press(view.find('a2ui:root:rename:save'));
  assert.deepEqual(projects.actions, [{ method: 'renameProject', args: ['prj_1', 'Volume knob'] }]);
  assert.equal(textOf(view.find('a2ui:root:name')), 'Volume knob', 'read again after the change');
  assert.deepEqual(changed, ['prj_1'], 'the app hears of it');

  await press(view.find('a2ui:root:archive'));
  assert.deepEqual(projects.actions.at(-1), { method: 'setProjectArchived', args: ['prj_1', true] });
  assert.match(textOf(view.find('a2ui:root:summary')), /^Archived/);
  assert.equal(textOf(view.find('a2ui:root:archive')), 'Unarchive');
  await press(view.find('a2ui:root:archive'));
  assert.deepEqual(projects.actions.at(-1), { method: 'setProjectArchived', args: ['prj_1', false] });

  await press(view.find('a2ui:root:export'));
  assert.deepEqual(projects.actions.at(-1), { method: 'exportProject', args: ['prj_1', 'Volume knob'] });
  assert.deepEqual(projects.shared, [{ uri: 'file:///cache/exports/Volume knob.refab', name: 'Volume knob.refab', bytes: 1234 }]);

  // A note: Edit opens the field; Save sends what the person typed.
  await press(view.find('a2ui:root:note:nte_1:edit'));
  assert.match(textOf(view.find('a2ui:root:note:nte_1')), /never passwords or codes/);
  await fire(view.find('a2ui:root:note:nte_1:text'), 'onChangeText', 'The shaft is a 6 mm D-shaft, 15 mm long.');
  await press(view.find('a2ui:root:note:nte_1:save'));
  assert.deepEqual(projects.actions.at(-1), { method: 'editProjectNote', args: ['prj_1', 'nte_1', 'The shaft is a 6 mm D-shaft, 15 mm long.'] });
  assert.equal(textOf(view.find('a2ui:root:note:nte_1:title')), 'The shaft is a 6 mm D-shaft, 15 mm long.');
  // Delete asks once.
  await press(view.find('a2ui:root:note:nte_2:delete'));
  assert.equal(projects.actions.at(-1)?.method, 'editProjectNote', 'asking sends nothing');
  assert.equal(textOf(view.find('a2ui:root:note:nte_2:delete:question')), 'Delete this note? This cannot be undone.');
  await press(view.find('a2ui:root:note:nte_2:delete:keep'));
  assert.ok(view.find('a2ui:root:note:nte_2'));
  await press(view.find('a2ui:root:note:nte_2:delete'));
  await press(view.find('a2ui:root:note:nte_2:delete:confirm'));
  assert.deepEqual(projects.actions.at(-1), { method: 'deleteProjectNote', args: ['prj_1', 'nte_2'] });
  assert.equal(view.find('a2ui:root:note:nte_2'), undefined);

  assert.deepEqual(agent.messages, [], 'nothing went to the agent');
  assert.equal(JSON.stringify(agent.sent).includes('Volume'), false);
  await view.unmount();
});

test('delete_asks_naming_what_goes', async () => {
  const { view, projects, agent, changed } = await render(projectCard());
  await press(view.find('a2ui:root:delete'));
  assert.deepEqual([...projects.actions], [], 'asking sends nothing');
  assert.equal(
    textOf(view.find('a2ui:root:delete:question')),
    'Delete “Amplifier knob”? This deletes its 1 design, 3 files and 2 notes, and its folder on your PC. Finished print jobs keep their history. This cannot be undone.',
  );
  await press(view.find('a2ui:root:delete:keep'));
  assert.equal(view.find('a2ui:root:delete:question'), undefined);
  assert.deepEqual([...projects.actions], []);
  // In use: the server's reason in words, and the project stays.
  await press(view.find('a2ui:root:delete'));
  projects.failNext = { code: 'project_in_use', status: 409 };
  await press(view.find('a2ui:root:delete:confirm'));
  assert.match(textOf(view.find('a2ui:root:status')), /still in use/);
  assert.ok(projects.projects.has('prj_1'));
  await press(view.find('a2ui:root:delete:confirm'));
  assert.deepEqual(projects.actions.map(c => c.method), ['deleteProject', 'deleteProject']);
  assert.match(textOf(view.find('a2ui:root:status')), /^Deleted/);
  assert.equal(view.find('a2ui:root:delete'), undefined, 'no controls for a project that is gone');
  assert.deepEqual(changed, ['prj_1']);
  assert.deepEqual(agent.messages, []);
  await view.unmount();

  // An empty project says so; a project without jobs says nothing of them.
  assert.equal(deleteQuestion({ name: 'Shelf', designs: [], files: [], notes: [], jobs: [] }), 'Delete “Shelf”? This deletes its folder on your PC. This cannot be undone.');
  assert.equal(projectFailureWords({ code: 'bad_project', message: 'project.json is missing' }), 'That file is not a project this PC can import. project.json is missing. Nothing was imported.');
});

test('project_controls_need_the_persons_tap: ProjectImportCard names the file and imports it from Import only', async () => {
  const { view, projects, agent, changed } = await render([{ id: 'root', component: 'ProjectImportCard', ...REFAB, fileId: 'fil_up' }]);
  assert.equal(textOf(view.find('a2ui:root:file')), 'knob-from-work.refab · 2.4 MB');
  assert.deepEqual([...projects.actions], []);
  projects.failNext = { code: 'bad_project', status: 422, message: 'an entry is outside the project' };
  await press(view.find('a2ui:root:import'));
  assert.match(textOf(view.find('a2ui:root:status')), /an entry is outside the project\. Nothing was imported\./);
  await press(view.find('a2ui:root:import'));
  assert.deepEqual(projects.actions, [
    { method: 'importProject', args: ['fil_up'] },
    { method: 'importProject', args: ['fil_up'] },
  ]);
  assert.match(textOf(view.find('a2ui:root:imported')), /^Imported as “Amplifier knob \(imported\)”/);
  assert.equal(view.find('a2ui:root:import'), undefined);
  assert.deepEqual(changed, [undefined]);
  assert.deepEqual(agent.messages, []);
  await view.unmount();
});

test('project_controls_need_the_persons_tap: ComputeTierCard pins a lower tier and detects again from its buttons', async () => {
  const { view, projects, agent } = await render([{ id: 'root', component: 'ComputeTierCard', ...REFAB }]);
  assert.equal(textOf(view.find('a2ui:root:tier')), 'NVIDIA graphics: full-quality scans');
  assert.equal(textOf(view.find('a2ui:root:gpu')), 'GeForce RTX 3060 · 12 GB');
  assert.equal(textOf(view.find('a2ui:root:engine')), 'Scan engine 3.3.0');
  const choices = view.findAll(i => /^a2ui:root:pin:/.test(String(i.props.testID))).map(i => [String(i.props.testID).split(':').at(-1), textOf(i), i.props.accessibilityState.checked]);
  assert.deepEqual(choices, [
    ['none', 'No limit', true],
    ['other_gpu', 'Other graphics', false],
    ['cpu', 'Processor only', false],
  ]);
  await press(view.find('a2ui:root:pin:none'));
  assert.deepEqual([...projects.actions], [], 'the pin in force: nothing to send');
  await press(view.find('a2ui:root:pin:cpu'));
  assert.deepEqual(projects.actions, [{ method: 'setComputePin', args: ['cpu'] }]);
  assert.equal(textOf(view.find('a2ui:root:tier')), 'Processor only: coarser scans');
  assert.match(textOf(view.find('a2ui:root:limited')), /Limited by your choice/);
  await press(view.find('a2ui:root:detect'));
  assert.deepEqual(projects.actions.at(-1), { method: 'detectCompute', args: [] });
  // Read again while it detects, until it is done.
  // The card polls every 5 ms here: wait on the clock, not a count of flushes.
  const until = Date.now() + 2000;
  while (view.find('a2ui:root:detecting') && Date.now() < until) {
    await new Promise(resolve => setTimeout(resolve, 10));
    await flush();
  }
  assert.ok(!view.find('a2ui:root:detecting'), 'still detecting after 2 s');
  assert.deepEqual(agent.messages, []);
  await view.unmount();
});

test('the cards say so where the app has no kit', async () => {
  const t = createTestSession();
  t.session.receive({
    version: '1.0',
    createSurface: {
      surfaceId: 'chat-1',
      catalogId: BASIC_CATALOG_ID,
      components: [
        { id: 'root', component: 'Column', children: ['a', 'b', 'c'] },
        { id: 'a', component: 'ProjectCard', ...REFAB, projectId: 'prj_1' },
        { id: 'b', component: 'ProjectImportCard', ...REFAB, fileId: 'fil_1' },
        { id: 'c', component: 'ComputeTierCard', ...REFAB },
      ],
    },
  });
  const view = await mount(createElement(RefabSurfaceView as never, { session: t.session, surfaceId: 'chat-1', primitives: TEST_PRIMITIVES }));
  await flush();
  assert.match(textOf(view.find('a2ui:root')), /This project is not available here.*Importing a project is not available here.*The scan tier is not available here/);
  await view.unmount();
});

test('export: Export shows only where the phone can share a file', async () => {
  const { view } = await render(projectCard(), new RecordingProjectApi(), { share: false });
  assert.ok(view.find('a2ui:root:rename'));
  assert.equal(view.find('a2ui:root:export'), undefined);
  await view.unmount();
  assert.equal(exportFileName('Amplifier knob'), 'Amplifier knob.refab');
  assert.equal(exportFileName('../../etc/passwd'), '_.._etc_passwd.refab');
  assert.equal(exportFileName('   '), 'project.refab');
  assert.equal(exportFileName('Knöb: v2'), 'Kn_b_ v2.refab');
});

test('design_progress_frames_move_the_open_cards', async () => {
  const designs = new RecordingDesignApi([design({ state: 'capturing' })]);
  const hub = new DesignProgressHub();
  const kit = { ...designKit(designs), pollMs: 60_000, progress: hub };
  const t = createTestSession(undefined, kit);
  t.session.receive({ version: '1.0', createSurface: { surfaceId: 'chat-1', catalogId: BASIC_CATALOG_ID, components: [{ id: 'root', component: 'DesignPreview', ...REFAB, designId: 'dsn_1' }] } });
  const view = await mount(createElement(RefabSurfaceView as never, { session: t.session, surfaceId: 'chat-1', primitives: TEST_PRIMITIVES }));
  await flush();
  const reads = (): number => designs.calls.filter(c => c.method === 'getDesign').length;
  const before = reads();
  // The run starts: the card reads the design once (it was not reading again), and shows the frame at once.
  designs.designs.set('dsn_1', design({ state: 'reconstructing' }));
  await act(async () => hub.publish({ type: 'design.progress', design_id: 'dsn_1', task: 'photogrammetry.reconstruct', stage: 'features', fraction: 0.25, message: 'Finding features', queued: false }));
  await flush();
  assert.equal(reads(), before + 1);
  await act(async () => hub.publish({ type: 'design.progress', design_id: 'dsn_1', task: 'photogrammetry.reconstruct', stage: 'sfm', fraction: 0.5, message: 'Placing the cameras', queued: false }));
  await flush();
  assert.match(textOf(view.find('a2ui:root')), /Placing the cameras · 50%/);
  assert.equal(reads(), before + 1, 'a working card moves on the frame without another read');
  // Another design's frame, and a malformed one, change nothing.
  await act(async () => hub.publish({ type: 'design.progress', design_id: 'dsn_other', stage: 'sfm', fraction: 0.9, queued: false } as never));
  await act(async () => hub.publish({ type: 'design.progress', design_id: 'dsn_1', stage: 'sfm', fraction: 'lots' } as never));
  await flush();
  assert.match(textOf(view.find('a2ui:root')), /Placing the cameras · 50%/);
  assert.deepEqual(t.agent.messages, []);
  await view.unmount();
});
