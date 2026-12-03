// The projects reader (projects.md, "HTTP API"): the requests it makes and
// what it returns, and the one person's route it sends, a note.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { RefabApi, RefabApiError } from '../src/api/client.ts';
import type { ApiRequest, ApiResponse, ApiTransport } from '../src/api/transport.ts';
import type { Project, ProjectSummary } from '../src/api/projects.ts';
import { NEEDS_ATTENTION_MARK, PROJECT_FILE_ROLES, attentionOf, needsAttentionWords } from '../src/index.ts';

function recorder(answer: (r: ApiRequest) => ApiResponse) {
  const sent: ApiRequest[] = [];
  const transport: ApiTransport = {
    async request(r) {
      sent.push(r);
      return answer(r);
    },
  };
  return { sent, api: new RefabApi(transport) };
}

const SUMMARY: ProjectSummary = {
  project_id: 'prj_01',
  name: 'Amplifier knob',
  status: 'active',
  designs: 1,
  files: 2,
  jobs: 1,
  notes: 2,
  bytes_total: 2562385,
  thumbnail_file_id: null,
  updated_at: '2026-12-03T11:30:00Z',
};

test('projects: the list, one project and its files are reads with no body', async () => {
  const project = { project_id: 'prj_01', name: 'Amplifier knob', files: [], notes: [] } as unknown as Project;
  const { sent, api } = recorder(r => {
    if (r.path.startsWith('/v1/projects?')) return { status: 200, body: JSON.stringify({ projects: [SUMMARY] }) };
    if (r.path.includes('/files')) return { status: 200, body: JSON.stringify({ files: [] }) };
    return { status: 200, body: JSON.stringify({ project }) };
  });
  assert.deepEqual(await api.listProjects({ status: 'all' }), [SUMMARY]);
  await api.listProjects();
  assert.equal((await api.getProject('prj/01')).name, 'Amplifier knob');
  assert.deepEqual(await api.listProjectFiles('prj_01', 'photo'), []);
  await api.listProjectFiles('prj_01');
  assert.deepEqual(
    sent.map(r => `${r.method} ${r.path}`),
    [
      'GET /v1/projects?status=all&limit=200',
      'GET /v1/projects?limit=200',
      'GET /v1/projects/prj%2F01',
      'GET /v1/projects/prj_01/files?role=photo',
      'GET /v1/projects/prj_01/files',
    ],
  );
  for (const r of sent) assert.equal(r.body, undefined);
});

test('projects: a note is one POST with only its text', async () => {
  const note = { note_id: 'nte_1', author: { kind: 'person', id: 'phone:pho_1', name: 'Pixel 8' }, text: 'PETG', imported: false, created_at: 'x', updated_at: 'x' };
  const { sent, api } = recorder(() => ({ status: 201, body: JSON.stringify({ note }) }));
  assert.deepEqual(await api.addProjectNote('prj_01', 'PETG'), note);
  assert.deepEqual(sent.map(r => [r.method, r.path, r.body]), [['POST', '/v1/projects/prj_01/notes', '{"text":"PETG"}']]);
});

test('projects: a refusal is the server error', async () => {
  const { api } = recorder(() => ({ status: 409, body: JSON.stringify({ error: { code: 'project_archived', message: 'archived' } }) }));
  await assert.rejects(api.addProjectNote('prj_01', 'x'), (e: unknown) => e instanceof RefabApiError && e.code === 'project_archived' && e.status === 409);
});

test("projects: a person's changes are one request each, with only what the person typed", async () => {
  const project = { project_id: 'prj_01', name: 'Knob', files: [], notes: [] } as unknown as Project;
  const note = { note_id: 'nte_01', text: 'x' };
  const file = { file_id: 'fil_01', kind: 'other', name: 'knob.refab', content_type: null, size_bytes: 10, sha256: '0' };
  const { sent, api } = recorder(r => {
    if (r.path.includes('/notes/')) return { status: 200, body: JSON.stringify(r.method === 'DELETE' ? { deleted: true } : { note }) };
    if (r.path.startsWith('/v1/files/')) return { status: 200, body: JSON.stringify({ file }) };
    if (r.method === 'DELETE') return { status: 200, body: JSON.stringify({ deleted: true }) };
    return { status: r.method === 'POST' ? 201 : 200, body: JSON.stringify({ project }) };
  });
  await api.renameProject('prj_01', 'Knob');
  await api.setProjectArchived('prj_01', true);
  await api.setProjectArchived('prj_01', false);
  await api.deleteProject('prj_01');
  await api.editProjectNote('prj_01', 'nte_01', 'The shaft is 6 mm.');
  await api.deleteProjectNote('prj_01', 'nte_01');
  await api.importProject('fil_01');
  assert.equal((await api.getFile('fil_01')).name, 'knob.refab');
  assert.deepEqual(
    sent.map(r => [r.method, r.path, r.body === undefined ? undefined : JSON.parse(r.body)]),
    [
      ['PATCH', '/v1/projects/prj_01', { name: 'Knob' }],
      ['PATCH', '/v1/projects/prj_01', { status: 'archived' }],
      ['PATCH', '/v1/projects/prj_01', { status: 'active' }],
      ['DELETE', '/v1/projects/prj_01', undefined],
      ['PATCH', '/v1/projects/prj_01/notes/nte_01', { text: 'The shaft is 6 mm.' }],
      ['DELETE', '/v1/projects/prj_01/notes/nte_01', undefined],
      ['POST', '/v1/projects/import', { file_id: 'fil_01' }],
      ['GET', '/v1/files/fil_01', undefined],
    ],
  );
});

test('projects: a refused delete carries the server code', async () => {
  const { api } = recorder(() => ({ status: 409, body: JSON.stringify({ error: { code: 'project_in_use', message: 'a print job is not final' } }) }));
  await assert.rejects(api.deleteProject('prj_01'), (e: unknown) => e instanceof RefabApiError && e.code === 'project_in_use');
});

test('projects: a project that needs attention is marked in the list and its read is refused with what to do (G-06)', async () => {
  const problem = "a file's SHA-256 differs from the manifest's";
  const marked: ProjectSummary = { ...SUMMARY, project_id: 'prj_02', name: 'Bracket', needs_attention: { problem } };
  const refusal = {
    error: {
      code: 'project_needs_attention',
      message: "the project's folder changed outside Refab",
      detail: { project_id: 'prj_02', name: 'Bracket', needs_attention: { problem } },
    },
  };
  const { api } = recorder(r =>
    r.path.startsWith('/v1/projects?')
      ? { status: 200, body: JSON.stringify({ projects: [{ ...SUMMARY, needs_attention: null }, marked] }) }
      : { status: 409, body: JSON.stringify(refusal) },
  );
  const list = await api.listProjects({ status: 'all' });
  assert.deepEqual(
    list.map(p => p.needs_attention ?? null),
    [null, { problem }],
  );
  const e = await api.getProject('prj_02').then(
    () => assert.fail('the read is refused'),
    (err: unknown) => err,
  );
  assert.deepEqual(attentionOf(e), { project_id: 'prj_02', name: 'Bracket', problem });
  assert.equal(attentionOf(new RefabApiError(409, 'project_in_use', 'busy')), undefined);
  assert.equal(attentionOf(new Error('x')), undefined);
  // A refusal without its detail still says the project needs attention.
  assert.deepEqual(attentionOf(new RefabApiError(409, 'project_needs_attention', 'x')), { project_id: undefined, name: undefined, problem: '' });

  assert.equal(NEEDS_ATTENTION_MARK, 'Needs attention');
  const words = needsAttentionWords(problem);
  assert.equal(
    words,
    "Refab could not read this project's folder on the PC: a file's SHA-256 differs from the manifest's. Put back what was changed in the folder (or restore it from a backup), then open the project again. Refab also checks it every time it starts.",
  );
  assert.ok(!/prj_|409|project_needs_attention/.test(words));
  assert.ok(needsAttentionWords('').startsWith("Refab could not read this project's folder on the PC. Put back"));
});

test('projects: the roles are the manifest schema roles', () => {
  assert.deepEqual([...PROJECT_FILE_ROLES].sort(), ['cad', 'file', 'gcode', 'model', 'photo', 'render', 'scan']);
});
