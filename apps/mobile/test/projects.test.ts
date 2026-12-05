// The menu's Projects (app-ui.md, "Projects"; projects.md; ADR-0033): the
// list newest first with the archived below, a project's page with its
// designs, files by role, notes and print jobs, a person's note, and
// `Ask about this project`, which only fills the composer. Nothing on these
// screens creates, uploads, slices or prints.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { ReactTestInstance } from 'react-test-renderer';
import { mountApp } from '../testkit/app.ts';
import type { Mounted } from '../testkit/render.ts';
import { fire, flush, isDisabled, press, textOf } from '../testkit/render.ts';
import { fileName, orderProjects, projectLine, projectsCount, sizeLabel } from '../src/ui/project-words.ts';
import { FramePc, KNOB, OLD, pid, SHELF } from './frame-pc.ts';
import { openMenu, openProject, openProjects } from './nav.ts';

const gets = (pc: FramePc): string[] => pc.requests.filter(r => r.method === 'GET').map(r => r.path);

/** The row test IDs under a group, in order. */
function rowsIn(group: ReactTestInstance | undefined): string[] {
  assert.ok(group, 'the group is shown');
  return group.findAll(i => typeof i.type === 'string' && /^projects:prj_[^:]+$/.test(String(i.props.testID))).map(i => String(i.props.testID).slice('projects:'.length));
}

/** True when the control sits in a human-only card the page placed (ProjectCard's own controls, P1-17). */
function inCard(i: ReactTestInstance): boolean {
  for (let p: ReactTestInstance | null = i.parent; p; p = p.parent) if (String(p.props.testID ?? '').startsWith('card:')) return true;
  return false;
}

/** Every pressable or text input the screen shows, outside the human-only cards (tested in project-cards.test.ts). */
function controls(view: Mounted): ReactTestInstance[] {
  return view.findAll(i => typeof i.type === 'string' && (typeof i.props.onPress === 'function' || typeof i.props.onChangeText === 'function') && !inCard(i));
}

test('projects_screen_lists_newest_first', async () => {
  const pc = new FramePc();
  // A fourth, active and the newest: it comes first.
  pc.projects.push({ ...pc.projects[0], project_id: pid('prj', 'P4'), name: 'Hose adapter', updated_at: new Date(Date.parse(pc.projects[1].updated_at) + 60_000).toISOString() });
  const { view } = await mountApp({ paired: true, pc });
  await openMenu(view);
  assert.equal(textOf(view.find('menu:projects:detail')), '3 saved', 'the menu counts the active ones');
  await openProjects(view);
  assert.ok(gets(pc).includes('/v1/projects?status=all&limit=200'));
  // Active, newest first; then Archived.
  assert.deepEqual(rowsIn(view.find('projects:active')), [pid('prj', 'P4'), KNOB, SHELF]);
  assert.deepEqual(rowsIn(view.find('projects:archived')), [OLD]);
  assert.match(textOf(view.find('projects:archived')), /^Archived/);
  // Each row says what the project holds and when it changed, in plain words.
  assert.equal(textOf(view.find(`projects:${KNOB}:detail`)), '1 design · 16 files · 2 notes · 1 print · 30 min ago');
  assert.equal(textOf(view.find(`projects:${SHELF}:detail`)), 'Empty · 3 d ago');
  assert.equal(pc.actions.length, 0, 'reading sends nothing');
  await view.unmount();

  // None: one line.
  const none = new FramePc();
  none.projects = [];
  const b = await mountApp({ paired: true, pc: none });
  await openMenu(b.view);
  assert.equal(textOf(b.view.find('menu:projects:detail')), 'None yet');
  await openProjects(b.view);
  assert.match(textOf(b.view.find('projects:none')), /No projects yet/);
  await b.view.unmount();

  // The order is the app's too, whatever order the server sends.
  const list = [
    { status: 'archived', updated_at: '2026-12-03T12:00:00Z', project_id: 'a' },
    { status: 'active', updated_at: '2026-12-01T00:00:00Z', project_id: 'b' },
    { status: 'active', updated_at: '2026-12-03T00:00:00Z', project_id: 'c' },
  ] as never;
  const ordered = orderProjects(list);
  assert.deepEqual(ordered.active.map(p => p.project_id), ['c', 'b']);
  assert.deepEqual(ordered.archived.map(p => p.project_id), ['a']);
  assert.equal(projectsCount(null), undefined);
  assert.equal(projectsCount(list), '2 saved');
});

test('project_page_shows_files_by_role', async () => {
  const pc = new FramePc();
  const { view } = await mountApp({ paired: true, pc });
  await openProject(view, KNOB);
  assert.ok(gets(pc).includes(`/v1/projects/${KNOB}`));
  const base = `project:${KNOB}`;
  // Each role in its group, in the page's order.
  const groups = view.byTestId(new RegExp(`^${base}:files:[a-z]+$`)).map(g => String(g.props.testID).split(':').at(-1));
  assert.deepEqual(groups, ['photo', 'render', 'model', 'cad', 'gcode', 'scan', 'file']);
  const titles = (role: string): string[] =>
    view.find(`${base}:files:${role}`)!.findAll(i => /:title$/.test(String(i.props.testID))).map(i => textOf(i));
  assert.match(textOf(view.find(`${base}:files:photo`)), /^Photos/);
  // Eight photos: the first six, and how many more.
  assert.deepEqual(titles('photo'), ['Photo 1', 'Photo 2', 'Photo 3', 'Photo 4', 'Photo 5', 'Photo 6']);
  assert.equal(textOf(view.find(`${base}:files:photo:more`)), 'and 2 more');
  assert.deepEqual(titles('render'), ['Control knob v1 · Iso view']);
  assert.deepEqual(titles('model'), ['Control knob v1 · STL', 'Control knob v1 · 3MF']);
  assert.deepEqual(titles('cad'), ['Control knob v1 · Design', 'Control knob v1 · STEP']);
  assert.deepEqual(titles('gcode'), ['Control knob v1 · G-code'], 'named after its job, not its ID');
  assert.deepEqual(titles('scan'), ['Control knob · Scan for CAD']);
  assert.deepEqual(titles('file'), ['shaft-drawing.pdf'], 'an upload keeps its name');
  assert.equal(textOf(view.find(`${base}:file:${pid('fil', 'M1')}:line`)), '120 KB');
  // The rest of the page: its design and version, notes newest first, its print job.
  assert.match(textOf(view.find(`${base}:designs`)), /Control knob.*Approved.*Version 1 · Approved for printing/);
  const notes = view.byTestId(new RegExp(`^${base}:note:nte_[^:]+$`)).map(n => String(n.props.testID).split(':').at(-1));
  assert.deepEqual(notes, [pid('nte', 'N2'), pid('nte', 'N1')]);
  assert.equal(textOf(view.find(`${base}:note:${pid('nte', 'N1')}:line`)), 'Refab Assistant · 1 h ago');
  assert.equal(textOf(view.find(`${base}:job:${pid('job', 'J1')}:line`)), 'Ender 3 · Done · 30 min ago');
  // No ID anywhere on the page.
  assert.doesNotMatch(textOf(view.find(base)), /\b[a-z]{3}_[0-9A-Z]{6,}/);
  assert.equal(pc.actions.length, 0);
  await view.unmount();

  // A file named after an ID is called by what it is.
  const project = { designs: [], jobs: [] };
  const f = (path: string, role: string, kind: string) => ({ path, role, from: { kind, design_id: null, version: null, job_id: null } }) as never;
  assert.equal(fileName(f(`gcode/${pid('job', 'J9')}.gcode`, 'gcode', 'slice'), project), 'G-code');
  assert.equal(fileName(f(`files/${pid('fil', 'X1')}.bin`, 'file', 'upload'), project), 'File');
  assert.equal(sizeLabel(512), '512 B');
  assert.equal(sizeLabel(2_481_152), '2.5 MB');
  assert.equal(projectLine({ designs: 2, files: 14, notes: 3, jobs: 0, updated_at: 'x' } as never, 0), '2 designs · 14 files · 3 notes');
});

test('ask_about_this_project_fills_the_composer', async () => {
  const pc = new FramePc();
  const { view } = await mountApp({ paired: true, pc });
  pc.push({ type: 'assistant.status', available: true });
  await flush();
  await openProject(view, KNOB);
  await press(view.find(`project:${KNOB}:ask`));
  assert.ok(view.find('chat'), 'back in the chat');
  assert.equal(view.find('chat:input')?.props.value, 'Amplifier knob: ');
  assert.equal(pc.framesFromApp.length, 0, 'only filled, not sent');
  assert.equal(pc.actions.length, 0);
  // The person finishes and sends it.
  await fire(view.find('chat:input'), 'onChangeText', 'Amplifier knob: make it 2 mm taller');
  await press(view.find('chat:send'));
  assert.deepEqual(
    pc.framesFromApp.map(f => (f.type === 'user.text' ? f.text : f.type)),
    ['Amplifier knob: make it 2 mm taller'],
  );
  await view.unmount();
});

test('project_screens_have_no_create_or_print_action', async () => {
  const pc = new FramePc();
  const { view } = await mountApp({ paired: true, pc });
  // What the screens offer: rows that open, the note input and its button, Ask, Back.
  const allowed = /^(back|menu:open|chip:.+|header:stop|projects:prj_[^:]+|project:prj_[^:]+:(ask|note:input|note:add))$/;
  const verbs = /print|slice|upload|create|new design|start|queue|approve|import|export|rename|archive|delete/i;
  const check = (where: string): void => {
    for (const c of controls(view)) {
      const id = String(c.props.testID);
      assert.match(id, allowed, `${where}: ${id} is a control the Projects screens may have`);
      if (id.startsWith('project:')) assert.doesNotMatch(String(c.props.accessibilityLabel ?? textOf(c)), verbs, `${where}: ${id} does not start work`);
    }
  };
  await openProjects(view);
  check('Projects');
  for (const id of [KNOB, SHELF, OLD]) {
    await openProject(view, id);
    check(id);
  }
  // Pressing every control there sends no request but a person's note.
  await openProject(view, KNOB);
  for (const c of controls(view).filter(i => String(i.props.testID).startsWith(`project:${KNOB}:`))) {
    if (typeof c.props.onPress === 'function') await press(c);
  }
  assert.deepEqual(pc.actions, [], 'the empty note sends nothing; Ask only fills the composer');
  await view.unmount();
});

test('a_person_adds_a_note_and_an_archived_project_takes_none', async () => {
  const pc = new FramePc();
  const { view } = await mountApp({ paired: true, pc });
  await openProject(view, KNOB);
  const base = `project:${KNOB}:note`;
  assert.match(textOf(view.find(base)), /never passwords or codes/);
  assert.ok(isDisabled(view.find(`${base}:add`)), 'nothing typed: nothing to add');
  await fire(view.find(`${base}:input`), 'onChangeText', '  The set screw is M3.  ');
  await press(view.find(`${base}:add`));
  await flush();
  assert.deepEqual(
    pc.actions.map(r => [r.method, r.path, r.body]),
    [['POST', `/v1/projects/${KNOB}/notes`, '{"text":"The set screw is M3."}']],
  );
  assert.equal(pc.framesFromApp.length, 0, 'nothing went to the Assistant');
  assert.equal(view.find(`${base}:input`)?.props.value, '');
  assert.equal(textOf(view.find(`${base}:status`)), 'Added');
  // Read again: the new note is first.
  const first = view.byTestId(new RegExp(`^project:${KNOB}:note:nte_[^:]+:title$`))[0];
  assert.equal(textOf(first), 'The set screw is M3.');
  await view.unmount();

  // Archived: no input, no button.
  const b = await mountApp({ paired: true, pc: new FramePc() });
  await openProject(b.view, OLD);
  assert.equal(b.view.find(`project:${OLD}:note:input`), undefined);
  assert.equal(b.view.find(`project:${OLD}:note:add`), undefined);
  assert.match(textOf(b.view.find(`project:${OLD}:summary`)), /^Archived/);
  await b.view.unmount();
});

test('a_project_gone_says_so', async () => {
  const pc = new FramePc();
  const { view } = await mountApp({ paired: true, pc });
  await openProjects(view);
  pc.projects = pc.projects.filter(p => p.project_id !== KNOB);
  await press(view.find(`projects:${KNOB}`));
  await flush();
  assert.equal(textOf(view.find(`project:${KNOB}:error`)), 'This project is no longer on your PC.');
  await view.unmount();
});
