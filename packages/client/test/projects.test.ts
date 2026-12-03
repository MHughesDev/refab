// The projects reader (projects.md, "HTTP API"): the requests it makes and
// what it returns, and the one person's route it sends, a note.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { RefabApi, RefabApiError } from '../src/api/client.ts';
import type { ApiRequest, ApiResponse, ApiTransport } from '../src/api/transport.ts';
import type { Project, ProjectSummary } from '../src/api/projects.ts';
import { PROJECT_FILE_ROLES } from '../src/index.ts';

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

test('projects: the roles are the manifest schema roles', () => {
  assert.deepEqual([...PROJECT_FILE_ROLES].sort(), ['cad', 'file', 'gcode', 'model', 'photo', 'render', 'scan']);
});
