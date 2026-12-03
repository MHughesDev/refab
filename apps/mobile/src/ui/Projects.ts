// The menu's Projects (app-ui.md, "Projects"; projects.md; ADR-0033): every
// saved project, newest first, the archived ones below, and a project's
// page: its designs and versions, its files by role, its notes (a person
// adds one here) and its print jobs. `Ask about this project` only fills
// the composer. The screens show and open what exists: nothing here starts
// a design, uploads, slices or prints; work starts in the chat (ADR-0029).
// Both read the API on open and on each frame refresh, without the socket
// or the model. The person's own Rename, Archive, Export, Delete and each
// note's Edit and Delete are ProjectCard's (P1-17), placed on the page by
// the project's ID, so they are the same human-only controls as in the chat.
// Photos and renders show a small picture, read over the pinned connection.
// A project whose folder no longer passes its checks (projects.md, "Needs
// attention"; G-06) carries a plain `Needs attention` mark in the list with
// what to do, and its page says the same with `Try again`, which reads it
// again (opening it is the re-read).

import { useEffect, useState } from 'react';
import type { RefabA2uiSession } from '#a2ui';
import type { RefabClient } from '../api/client.ts';
import { RefabApiError } from '../api/client.ts';
import type { Project, ProjectSummary } from '../api/projects.ts';
import { NEEDS_ATTENTION_MARK, NOTE_MAX_CHARS, attentionOf, needsAttentionWords } from '../api/projects.ts';
import { stateText } from '../status/frame.ts';
import { SPACE, useTheme } from '../theme/index.ts';
import { Button, GroupLabel, h, LinkRow, usePlatform } from './kit.ts';
import { LocalCardView } from './local-cards.ts';
import {
  agoOf,
  designStateText,
  filesByRole,
  notesNewestFirst,
  orderProjects,
  projectLine,
  sizeLabel,
  versionStateText,
} from './project-words.ts';

/** How many files of one role the page lists before `and N more`. */
export const FILES_SHOWN = 6;

function failure(e: unknown, fallback: string): string {
  if (e instanceof RefabApiError) return e.status === 404 ? 'This project is no longer on your PC.' : fallback;
  return e instanceof Error && e.message ? e.message : fallback;
}

/** Reads `load()` on open and again whenever `tick` changes; a failed read keeps what was shown. */
function useRead<T>(load: () => Promise<T>, keys: readonly unknown[], fallback: string): { value: T | undefined; failed: string | undefined; error: unknown } {
  const [value, setValue] = useState<T | undefined>(undefined);
  const [failed, setFailed] = useState<{ text: string; error: unknown } | undefined>(undefined);
  useEffect(() => {
    let live = true;
    load().then(
      v => {
        if (!live) return;
        setValue(v);
        setFailed(undefined);
      },
      (e: unknown) => {
        if (live) setFailed({ text: failure(e, fallback), error: e });
      },
    );
    return () => {
      live = false;
    };
  }, keys);
  return { value, failed: failed?.text, error: failed?.error };
}

/** A project that needs attention: the plain mark and what to do (projects.md, "Needs attention"). */
function AttentionNote({ testID, problem }: { testID: string; problem: string | undefined }): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s } = useTheme();
  return h(
    P.View as never,
    { testID, style: { gap: 4 } },
    h(P.Text as never, { testID: `${testID}:mark`, style: s.error }, NEEDS_ATTENTION_MARK),
    h(P.Text as never, { testID: `${testID}:words`, style: s.meta }, needsAttentionWords(problem)),
  );
}

/** The menu's Projects: active projects newest first, then `Archived`. */
export function ProjectsBody({
  client,
  tick,
  nowS,
  onProject,
}: {
  client: RefabClient;
  tick: number;
  nowS: number;
  onProject: (project: ProjectSummary) => void;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s } = useTheme();
  const { value: list, failed } = useRead(() => client.listProjects({ status: 'all' }), [client, tick], 'The projects could not be read.');
  const { active, archived } = orderProjects(list ?? []);
  const rows = (items: ProjectSummary[]) =>
    items.map((p, i) => {
      const attention = p.needs_attention ?? undefined;
      const row = h(LinkRow, {
        key: p.project_id,
        testID: `projects:${p.project_id}`,
        icon: 'folder',
        label: p.name,
        detail: attention ? `${NEEDS_ATTENTION_MARK} · ${projectLine(p, nowS)}` : projectLine(p, nowS),
        mark: attention ? { mark: 'needs_you' } : undefined,
        last: i === items.length - 1 && !attention,
        onPress: () => onProject(p),
      });
      if (!attention) return row;
      return h(
        P.View as never,
        { key: p.project_id, style: { paddingBottom: SPACE.s } },
        row,
        h(P.Text as never, { testID: `projects:${p.project_id}:attention`, style: s.meta }, needsAttentionWords(attention.problem)),
      );
    });
  return h(
    P.View as never,
    { testID: 'projects', style: { gap: SPACE.l } },
    failed ? h(P.Text as never, { testID: 'projects:error', style: s.error }, failed) : null,
    list && list.length === 0
      ? h(
          P.View as never,
          { testID: 'projects:none', style: { paddingVertical: SPACE.xxl, alignItems: 'center', gap: SPACE.s } },
          h(P.Text as never, { style: s.title }, 'No projects yet'),
          h(P.Text as never, { style: { ...s.muted, textAlign: 'center' } }, 'What you make with the Assistant is kept here.'),
        )
      : null,
    active.length > 0 ? h(P.View as never, { testID: 'projects:active' }, rows(active)) : null,
    archived.length > 0 ? h(P.View as never, { testID: 'projects:archived' }, h(GroupLabel, { text: 'Archived' }), rows(archived)) : null,
  );
}

/** A photo's or render's picture, read over the pinned connection; nothing while it cannot be read. */
function Picture({ testID, fileId, label, read }: { testID: string; fileId: string; label: string; read: (fileId: string) => Promise<string> }): ReturnType<typeof h> | null {
  const { primitives: P } = usePlatform();
  const [uri, setUri] = useState<string | undefined>(undefined);
  useEffect(() => {
    let live = true;
    read(fileId).then(
      u => live && setUri(u),
      () => undefined,
    );
    return () => {
      live = false;
    };
  }, [fileId, read]);
  if (!uri) return null;
  return h(P.Image as never, { testID, source: { uri }, accessibilityLabel: label, style: { width: 44, height: 44, borderRadius: 6 } });
}

/** One line of a list on the project page: a title and a muted line under it, and a picture beside them for a photo or render. */
function Line({ testID, title, line, last, picture }: { testID: string; title: string; line?: string; last?: boolean; picture?: ReturnType<typeof h> | null }): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s } = useTheme();
  const text = h(
    P.View as never,
    { style: { gap: 2, flex: 1 } },
    h(P.Text as never, { testID: `${testID}:title`, style: s.body }, title),
    line ? h(P.Text as never, { testID: `${testID}:line`, style: s.meta }, line) : null,
  );
  return h(
    P.View as never,
    {
      testID,
      style: { flexDirection: 'row', alignItems: 'center', gap: SPACE.m, paddingVertical: SPACE.s, minHeight: 44, ...(last ? {} : { borderBottomWidth: 1, borderColor: s.hairline.backgroundColor }) },
    },
    picture ?? null,
    text,
  );
}

/** A person's note: the input, a line that says notes are not for secrets, and `Add note`. */
function AddNote({ client, projectId, onAdded }: { client: RefabClient; projectId: string; onAdded: () => void }): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s, color } = useTheme();
  const [text, setText] = useState('');
  const [state, setState] = useState<{ phase: 'idle' | 'busy' | 'done' | 'failed'; text?: string }>({ phase: 'idle' });
  const base = `project:${projectId}:note`;
  const add = (): void => {
    const typed = text.trim();
    if (typed.length === 0 || state.phase === 'busy') return;
    setState({ phase: 'busy' });
    client.addProjectNote(projectId, typed).then(
      () => {
        setText('');
        setState({ phase: 'done', text: 'Added' });
        onAdded();
      },
      (e: unknown) => {
        const code = e instanceof RefabApiError ? e.code : undefined;
        const why =
          code === 'project_archived'
            ? 'This project is archived.'
            : code === 'too_many_notes'
              ? 'This project already holds 500 notes.'
              : e instanceof RefabApiError
                ? 'That did not go through. Try again.'
                : failure(e, 'That did not go through. Try again.');
        setState({ phase: 'failed', text: why });
      },
    );
  };
  return h(
    P.View as never,
    { testID: base, style: { gap: SPACE.s, paddingTop: SPACE.s } },
    h(P.TextInput as never, {
      testID: `${base}:input`,
      accessibilityLabel: 'A note about this project',
      placeholder: 'A fact worth remembering',
      placeholderTextColor: color.muted,
      multiline: true,
      maxLength: NOTE_MAX_CHARS,
      value: text,
      onChangeText: setText,
      style: { ...s.input, paddingVertical: SPACE.s },
    }),
    h(P.Text as never, { style: s.meta }, 'Notes are for facts about the project, never passwords or codes.'),
    h(Button, {
      testID: `${base}:add`,
      label: 'Add note',
      tone: 'secondary',
      icon: 'plus',
      compact: true,
      disabled: text.trim().length === 0 || state.phase === 'busy',
      onPress: add,
    }),
    state.text ? h(P.Text as never, { testID: `${base}:status`, style: state.phase === 'failed' ? s.error : s.secondary, accessibilityLiveRegion: 'polite' }, state.text) : null,
  );
}

/** A project's page, under the screen's header (its name and Back). */
export function ProjectBody({
  client,
  session,
  pictures,
  projectId,
  tick,
  nowS,
  onLoaded,
  onAsk,
}: {
  client: RefabClient;
  /** The renderer's session, for ProjectCard's controls on the page. */
  session: RefabA2uiSession;
  /** Reads a photo or render as a picture; absent where this phone cannot (names only then). */
  pictures?: (fileId: string) => Promise<string>;
  projectId: string;
  tick: number;
  nowS: number;
  /** The project as read, for the screen's title. */
  onLoaded?: (project: Project) => void;
  onAsk: (project: Project) => void;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s } = useTheme();
  const [added, setAdded] = useState(0);
  const [again, setAgain] = useState(0);
  const { value: read, failed, error } = useRead(
    () =>
      client.getProject(projectId).then(p => {
        onLoaded?.(p);
        return p;
      }),
    [client, projectId, tick, added, again],
    'The project could not be read.',
  );
  const base = `project:${projectId}`;
  // Its folder no longer passes its checks: the mark, what to do, and `Try
  // again` (the read is the re-read). Nothing of the project is shown.
  const attention = attentionOf(error);
  if (attention) {
    return h(
      P.View as never,
      { testID: base, style: { gap: SPACE.l } },
      h(AttentionNote, { testID: `${base}:attention`, problem: attention.problem }),
      h(Button, { testID: `${base}:again`, label: 'Try again', tone: 'secondary', compact: true, onPress: () => setAgain(a => a + 1) }),
    );
  }
  const project = read;
  if (!project) {
    return h(P.View as never, { testID: base }, failed ? h(P.Text as never, { testID: `${base}:error`, style: s.error }, failed) : null);
  }
  const groups = filesByRole(project);
  const notes = notesNewestFirst(project.notes);
  const jobs = [...project.jobs].sort((a, b) => Date.parse(b.updated_at) - Date.parse(a.updated_at));
  const empty = project.designs.length === 0 && project.files.length === 0 && project.jobs.length === 0 && project.notes.length === 0;
  return h(
    P.View as never,
    { testID: base, style: { gap: SPACE.l } },
    failed ? h(P.Text as never, { testID: `${base}:error`, style: s.error }, failed) : null,
    h(
      P.Text as never,
      { testID: `${base}:summary`, style: s.secondary },
      [project.status === 'archived' ? 'Archived' : undefined, sizeLabel(project.bytes_total), agoOf(project.updated_at, nowS) ? `Updated ${agoOf(project.updated_at, nowS)}` : undefined]
        .filter(Boolean)
        .join(' · '),
    ),
    empty ? h(P.Text as never, { testID: `${base}:empty`, style: s.muted }, 'Nothing here yet.') : null,
    // Designs and their versions, newest version first.
    project.designs.length > 0
      ? h(
          P.View as never,
          { testID: `${base}:designs` },
          h(GroupLabel, { text: 'Designs' }),
          project.designs.map(d =>
            h(
              P.View as never,
              { key: d.design_id, testID: `${base}:design:${d.design_id}`, style: { paddingTop: SPACE.s } },
              h(P.Text as never, { style: s.strong }, d.name),
              h(P.Text as never, { testID: `${base}:design:${d.design_id}:state`, style: s.meta }, designStateText(d.state)),
              [...d.versions]
                .sort((a, b) => b.version - a.version)
                .map((v, i, all) =>
                  h(Line, {
                    key: v.version_id,
                    testID: `${base}:version:${v.version_id}`,
                    title: `Version ${v.version} · ${versionStateText(v.state)}`,
                    line: [v.change_summary || undefined, agoOf(v.created_at, nowS)].filter(Boolean).join(' · '),
                    last: i === all.length - 1,
                  }),
                ),
            ),
          ),
        )
      : null,
    // Files by role.
    groups.map(g =>
      h(
        P.View as never,
        { key: g.role, testID: `${base}:files:${g.role}` },
        h(GroupLabel, { text: g.label }),
        g.files.slice(0, FILES_SHOWN).map(({ file, name }, i, shown) =>
          h(Line, {
            key: file.file_id,
            testID: `${base}:file:${file.file_id}`,
            title: name,
            line: sizeLabel(file.bytes),
            last: i === shown.length - 1 && g.files.length <= FILES_SHOWN,
            picture:
              pictures && (g.role === 'photo' || g.role === 'render')
                ? h(Picture, { testID: `${base}:file:${file.file_id}:picture`, fileId: file.file_id, label: name, read: pictures })
                : null,
          }),
        ),
        g.files.length > FILES_SHOWN ? h(P.Text as never, { testID: `${base}:files:${g.role}:more`, style: { ...s.meta, paddingVertical: SPACE.s } }, `and ${g.files.length - FILES_SHOWN} more`) : null,
      ),
    ),
    // Notes, newest first, each with ProjectCard's Edit and Delete; a person adds one to an active project.
    h(
      P.View as never,
      { testID: `${base}:notes` },
      h(GroupLabel, { text: 'Notes' }),
      // Read again (remounted) after a note is added here, and after the frame's own reads.
      h(LocalCardView, { key: `notes:${added}:${notes.length}:${notes[0]?.note_id ?? ''}`, session, card: { component: 'ProjectCard', projectId }, part: 'notes' }),
      project.status === 'active' ? h(AddNote, { client, projectId, onAdded: () => setAdded(a => a + 1) }) : null,
    ),
    // Print jobs made from it.
    jobs.length > 0
      ? h(
          P.View as never,
          { testID: `${base}:jobs` },
          h(GroupLabel, { text: 'Print jobs' }),
          jobs.map((j, i) =>
            h(Line, {
              key: j.job_id,
              testID: `${base}:job:${j.job_id}`,
              title: j.name,
              line: [j.printer_name ?? 'Removed printer', stateText(j.state), agoOf(j.updated_at, nowS)].filter(Boolean).join(' · '),
              last: i === jobs.length - 1,
            }),
          ),
        )
      : null,
    h(LinkRow, { testID: `${base}:ask`, icon: 'chat', label: 'Ask about this project', last: true, onPress: () => onAsk(project) }),
    // The person's own controls: ProjectCard's Rename, Archive, Export and Delete.
    h(LocalCardView, { key: `controls:${project.name}:${project.status}`, session, card: { component: 'ProjectCard', projectId }, part: 'controls' }),
  );
}
