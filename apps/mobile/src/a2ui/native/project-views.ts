// Views for the project cards and the scan tier card (app-socket.md, "Cards";
// projects.md; photos-to-cad.md, "A pinned lower tier"):
//
// - ProjectCard (human-only): a saved project's designs, versions, files,
//   print jobs and notes, with the person's own Rename, Archive or Unarchive,
//   Export (download, then the share sheet), Delete (after a question that
//   names what goes), and each note's Edit and Delete. The project page of
//   the app places the same card's two parts (`ProjectControlsPart`,
//   `ProjectNotesPart`), so the controls are one component everywhere.
// - ProjectImportCard (human-only): an uploaded .refab's name and size, and
//   Import.
// - ComputeTierCard (human-only, no ID): the tier, the GPU, the scan engine,
//   the firewall's line for phones (read-only), the pin's choices and Detect
//   again.
//
// A project whose folder no longer passes its checks (projects.md, "Needs
// attention"; G-06) shows the plain `Needs attention` mark, what to do, and
// `Try again`, which reads it again; nothing else of it.
//
// Everything shown is read from the Refab API by the IDs the Assistant gave.
// Every change runs through HumanOnlyGate with an activation made from the
// tap itself, and a name or a note's text comes from the field in the card,
// never from the Assistant. Nothing here dispatches anything to the agent.

import { useEffect, useRef, useState } from 'react';
import { firewallWords, pinChoices } from '@refab/client/api/compute';
import { NEEDS_ATTENTION_MARK, attentionOf, needsAttentionWords } from '@refab/client/api/projects';
import type { AttentionRefusal } from '@refab/client/api/projects';
import type { ComputeStatus, ComputeTier, PinnedTier } from '@refab/client/api/compute';
import { stateText } from '@refab/client/status/frame';
import { userActivationFromPress } from '../core/human-only.ts';
import type { HumanOnlyCalls, HumanOnlyFunctionName, PressEventLike } from '../core/human-only.ts';
import { NOTE_MAX, PROJECT_NAME_MAX } from '../core/project.ts';
import type { ComputeKit, Project, ProjectKit } from '../core/project.ts';
import { h, layoutProps, testIdOf, useKit } from './kit.ts';
import type { ViewComponent, ViewProps } from './kit.ts';
import { ActionButton, idProp, Unavailable, useCardStyles } from './refab-views.ts';
import { failureWords } from './design-views.ts';
import { agoOf, designStateText, filesByRole, noteLine, notesNewestFirst, sizeLabel, versionStateText } from '../../ui/project-words.ts';
import { pressable, SPACE, useTheme } from '../../theme/index.ts';

/** How often the scan tier card reads the PC again while it detects. */
export const COMPUTE_POLL_MS = 3000;

function useProjectKit(): ProjectKit | undefined {
  return useKit().humanOnly?.projects;
}

function useComputeKit(): ComputeKit | undefined {
  return useKit().humanOnly?.compute;
}

// ---------------------------------------------------------------------------
// Words

const PROJECT_ERRORS: Record<string, string> = {
  project_in_use: 'This project is still in use: one of its designs is being worked on or one of its prints has not finished. Try again when it is done.',
  not_found: 'This project is no longer on your PC.',
  export_too_large: 'This project is larger than 4 GB, too large to export.',
  too_large: 'This file is larger than 4 GB, too large to import.',
  ERR_TOO_LARGE: 'This project is larger than 4 GB, too large to export.',
};

/** What to tell the person when a project change failed. */
export function projectFailureWords(e: unknown): string {
  if (e && typeof e === 'object') {
    const err = e as { code?: unknown; message?: unknown };
    if (err.code === 'bad_project') {
      const why = typeof err.message === 'string' && err.message.length > 0 ? ` ${err.message.replace(/\.?$/, '.')}` : '';
      return `That file is not a project this PC can import.${why} Nothing was imported.`;
    }
    if (typeof err.code === 'string' && PROJECT_ERRORS[err.code]) return PROJECT_ERRORS[err.code];
    if (err.code === 'bad_request' && typeof err.message === 'string' && err.message.length > 0) return `${err.message.charAt(0).toUpperCase()}${err.message.slice(1)}.`;
  }
  return failureWords(e);
}

function count(n: number, one: string, many: string): string | undefined {
  return n > 0 ? `${n} ${n === 1 ? one : many}` : undefined;
}

function list(parts: (string | undefined)[]): string {
  const p = parts.filter((x): x is string => !!x);
  return p.length <= 1 ? (p[0] ?? '') : `${p.slice(0, -1).join(', ')} and ${p.at(-1)}`;
}

/** The delete question: the project by name and what goes with it (app-socket.md, "Cards"). */
export function deleteQuestion(project: Pick<Project, 'name' | 'designs' | 'files' | 'notes' | 'jobs'>): string {
  const holds = list([count(project.designs.length, 'design', 'designs'), count(project.files.length, 'file', 'files'), count(project.notes.length, 'note', 'notes')]);
  const what = holds ? `its ${holds}, and its folder on your PC` : 'its folder on your PC';
  const jobs = project.jobs.length > 0 ? ' Finished print jobs keep their history.' : '';
  return `Delete “${project.name}”? This deletes ${what}.${jobs} This cannot be undone.`;
}

const TIER_WORDS: Record<ComputeTier, string> = {
  cuda: 'NVIDIA graphics: full-quality scans',
  other_gpu: 'Other graphics: scans run on the processor for now, coarser',
  cpu: 'Processor only: coarser scans',
};

const PIN_WORDS: Record<'none' | 'other_gpu' | 'cpu', string> = {
  none: 'No limit',
  other_gpu: 'Other graphics',
  cpu: 'Processor only',
};

// ---------------------------------------------------------------------------
// Loading and running

type RunState = { phase: 'idle' } | { phase: 'busy' } | { phase: 'done'; message: string } | { phase: 'failed'; message: string };

/** Runs a human-only function from a tap; the activation is made from the press event, synchronously. */
function useRun(words: (e: unknown) => string = projectFailureWords): {
  state: RunState;
  run: <N extends HumanOnlyFunctionName>(event: PressEventLike, name: N, args: HumanOnlyCalls[N], done: (result: unknown) => string | undefined, after?: (result: unknown) => void) => void;
  clear: () => void;
} {
  const { humanOnly } = useKit();
  const [state, setState] = useState<RunState>({ phase: 'idle' });
  const live = useRef(true);
  useEffect(
    () => () => {
      live.current = false;
    },
    [],
  );
  const run = <N extends HumanOnlyFunctionName>(
    event: PressEventLike,
    name: N,
    args: HumanOnlyCalls[N],
    done: (result: unknown) => string | undefined,
    after?: (result: unknown) => void,
  ): void => {
    if (!humanOnly || state.phase === 'busy') return;
    let activation;
    try {
      activation = userActivationFromPress(event);
    } catch {
      setState({ phase: 'failed', message: 'Tap the button to do this.' });
      return;
    }
    setState({ phase: 'busy' });
    humanOnly.run(name, args, activation).then(
      result => {
        if (!live.current) return;
        const message = done(result);
        setState(message ? { phase: 'done', message } : { phase: 'idle' });
        after?.(result);
      },
      (e: unknown) => {
        if (!live.current) return;
        setState({ phase: 'failed', message: words(e) });
      },
    );
  };
  return { state, run, clear: () => setState({ phase: 'idle' }) };
}

interface Loaded<T> {
  data?: T;
  error?: string;
  /** The API said the thing is not there (404). */
  gone?: boolean;
  /** The project needs attention (`409 project_needs_attention`): what the refusal says. */
  attention?: AttentionRefusal;
  reload: () => void;
}

/** Reads a project by ID, again on `reload`. */
function useProject(kit: ProjectKit | undefined, projectId: string | undefined): Loaded<Project> {
  const [state, setState] = useState<{ data?: Project; error?: string; gone?: boolean; attention?: AttentionRefusal }>({});
  const [round, setRound] = useState(0);
  useEffect(() => {
    if (!kit || !projectId) return undefined;
    let live = true;
    kit.api.getProject(projectId).then(
      data => live && setState({ data }),
      (e: unknown) => {
        if (!live) return;
        const attention = attentionOf(e);
        if (attention) {
          setState({ attention, error: needsAttentionWords(attention.problem) });
          return;
        }
        const gone = !!e && typeof e === 'object' && ((e as { status?: unknown }).status === 404 || (e as { code?: unknown }).code === 'not_found');
        setState(s => ({ ...s, gone, error: gone ? 'This project is no longer on your PC.' : 'Could not load this project from Refab.' }));
      },
    );
    return () => {
      live = false;
    };
  }, [kit, projectId, round]);
  return { ...state, reload: () => setRound(r => r + 1) };
}

function Text({ text, tone = 'detail', testID, live }: { text: string | undefined; tone?: 'detail' | 'text' | 'error' | 'title' | 'label'; testID?: string; live?: boolean }): unknown {
  const { primitives: P } = useKit();
  const styles = useCardStyles();
  if (!text) return null;
  return h(P.Text as never, { testID, style: styles[tone], accessibilityLiveRegion: live || tone === 'error' ? 'polite' : undefined }, text);
}

function RunLine({ testID, state, error }: { testID: string; state: RunState; error?: string }): unknown {
  const text = error ?? (state.phase === 'done' || state.phase === 'failed' ? state.message : undefined);
  return h(Text, { testID, text, tone: state.phase === 'failed' || error ? 'error' : 'detail', live: true });
}

function Row({ children }: { children: unknown }): unknown {
  const { primitives: P } = useKit();
  const styles = useCardStyles();
  return h(P.View as never, { style: { ...styles.row, gap: SPACE.s } }, children as never);
}

function Field({ testID, label, value, onChange, maxLength, multiline }: { testID: string; label: string; value: string; onChange: (v: string) => void; maxLength: number; multiline?: boolean }): unknown {
  const { primitives: P } = useKit();
  const styles = useCardStyles();
  return h(P.TextInput as never, { testID, accessibilityLabel: label, value, onChangeText: onChange, maxLength, multiline: !!multiline, style: styles.input });
}

/** After a change: the card reads again, and the app hears of it (the page's title, the list). */
function useChanged(kit: ProjectKit | undefined, reload: () => void): (projectId: string) => void {
  return projectId => {
    reload();
    kit?.onChanged?.(projectId);
  };
}

// ---------------------------------------------------------------------------
// The project's controls: Rename, Archive, Export, Delete

function ProjectControls({ base, project, reload }: { base: string; project: Project; reload: () => void }): unknown {
  const { primitives: P } = useKit();
  const kit = useProjectKit();
  const [mode, setMode] = useState<'idle' | 'rename' | 'delete' | 'deleted'>('idle');
  const [name, setName] = useState(project.name);
  const { state, run, clear } = useRun();
  const changed = useChanged(kit, reload);
  const busy = state.phase === 'busy';
  const id = project.project_id;
  if (mode === 'deleted') return h(Text, { testID: `${base}:status`, text: 'Deleted. This project is no longer on your PC.', tone: 'text', live: true });
  if (mode === 'rename') {
    const typed = name.trim();
    return h(
      P.View as never,
      { testID: `${base}:rename:form`, style: { gap: SPACE.s } },
      h(Text, { text: 'New name', tone: 'label' }),
      h(Field, { testID: `${base}:rename:name`, label: 'The project’s new name', value: name, onChange: setName, maxLength: PROJECT_NAME_MAX }),
      h(
        Row,
        null,
        h(ActionButton, {
          testID: `${base}:rename:save`,
          label: 'Save',
          tone: 'primary',
          disabled: busy || typed.length === 0 || typed === project.name,
          onPress: event =>
            run(event, 'renameProject', { projectId: id, name }, () => 'Renamed.', () => {
              setMode('idle');
              changed(id);
            }),
        }),
        h(ActionButton, { testID: `${base}:rename:cancel`, label: 'Cancel', tone: 'secondary', disabled: busy, onPress: () => setMode('idle') }),
      ),
      h(RunLine, { testID: `${base}:status`, state }),
    );
  }
  if (mode === 'delete') {
    return h(
      P.View as never,
      { testID: `${base}:delete:ask`, style: { gap: SPACE.s } },
      h(Text, { testID: `${base}:delete:question`, text: deleteQuestion(project), tone: 'text' }),
      h(
        Row,
        null,
        h(ActionButton, {
          testID: `${base}:delete:confirm`,
          label: 'Delete for good',
          tone: 'danger',
          disabled: busy,
          onPress: event =>
            run(event, 'deleteProject', { projectId: id }, () => undefined, () => {
              setMode('deleted');
              kit?.onChanged?.(id);
            }),
        }),
        h(ActionButton, {
          testID: `${base}:delete:keep`,
          label: 'Keep it',
          tone: 'secondary',
          disabled: busy,
          onPress: () => {
            clear();
            setMode('idle');
          },
        }),
      ),
      h(RunLine, { testID: `${base}:status`, state }),
    );
  }
  const archived = project.status === 'archived';
  return h(
    P.View as never,
    { testID: `${base}:controls`, style: { gap: SPACE.s } },
    h(
      Row,
      null,
      h(ActionButton, {
        testID: `${base}:rename`,
        label: 'Rename',
        tone: 'secondary',
        disabled: busy,
        onPress: () => {
          clear();
          setName(project.name);
          setMode('rename');
        },
      }),
      h(ActionButton, {
        testID: `${base}:archive`,
        label: archived ? 'Unarchive' : 'Archive',
        tone: 'secondary',
        disabled: busy,
        onPress: event =>
          run(event, 'archiveProject', { projectId: id, archived: !archived }, () => (archived ? 'Back with your projects.' : 'Archived.'), () => changed(id)),
      }),
      kit?.share
        ? h(ActionButton, {
            testID: `${base}:export`,
            label: 'Export',
            tone: 'secondary',
            disabled: busy,
            onPress: event => run(event, 'exportProject', { projectId: id, name: project.name }, () => undefined),
          })
        : null,
      h(ActionButton, {
        testID: `${base}:delete`,
        label: 'Delete',
        tone: 'danger',
        disabled: busy,
        onPress: () => {
          clear();
          setMode('delete');
        },
      }),
    ),
    busy ? h(Text, { testID: `${base}:busy`, text: 'Working…', live: true }) : null,
    h(RunLine, { testID: `${base}:status`, state }),
  );
}

// ---------------------------------------------------------------------------
// The project's notes: each with Edit and Delete

function NoteItem({ base, projectId, note, last, nowS, editing, setEditing, reload }: {
  base: string;
  projectId: string;
  note: Project['notes'][number];
  last: boolean;
  nowS: number;
  editing: string | undefined;
  setEditing: (v: string | undefined) => void;
  reload: () => void;
}): unknown {
  const { primitives: P } = useKit();
  const kit = useProjectKit();
  const styles = useCardStyles();
  const theme = useTheme();
  const { state, run, clear } = useRun();
  const [text, setText] = useState(note.text);
  const changed = useChanged(kit, reload);
  const at = `${base}:note:${note.note_id}`;
  const busy = state.phase === 'busy';
  const mine = editing === `edit:${note.note_id}` ? 'edit' : editing === `delete:${note.note_id}` ? 'delete' : undefined;
  const typed = text.trim();
  const hairline = last ? {} : { borderBottomWidth: 1, borderColor: theme.styles.hairline.backgroundColor };
  return h(
    P.View as never,
    { testID: at, style: { gap: 4, paddingVertical: SPACE.s, minHeight: 44, ...hairline } },
    mine === 'edit'
      ? h(
          P.View as never,
          { style: { gap: SPACE.s } },
          h(Field, { testID: `${at}:text`, label: 'The note', value: text, onChange: setText, maxLength: NOTE_MAX, multiline: true }),
          h(Text, { text: 'Notes are for facts about the project, never passwords or codes.' }),
          h(
            Row,
            null,
            h(ActionButton, {
              testID: `${at}:save`,
              label: 'Save',
              tone: 'primary',
              disabled: busy || typed.length === 0 || typed === note.text,
              onPress: event =>
                run(event, 'editProjectNote', { projectId, noteId: note.note_id, text }, () => 'Saved.', () => {
                  setEditing(undefined);
                  changed(projectId);
                }),
            }),
            h(ActionButton, { testID: `${at}:cancel`, label: 'Cancel', tone: 'secondary', disabled: busy, onPress: () => setEditing(undefined) }),
          ),
        )
      : h(P.Text as never, { testID: `${at}:title`, style: styles.text }, note.text),
    h(P.Text as never, { testID: `${at}:line`, style: styles.detail }, noteLine(note, nowS)),
    mine === 'delete'
      ? h(
          P.View as never,
          { style: { gap: SPACE.s } },
          h(Text, { testID: `${at}:delete:question`, text: 'Delete this note? This cannot be undone.', tone: 'text' }),
          h(
            Row,
            null,
            h(ActionButton, {
              testID: `${at}:delete:confirm`,
              label: 'Delete',
              tone: 'danger',
              disabled: busy,
              onPress: event =>
                run(event, 'deleteProjectNote', { projectId, noteId: note.note_id }, () => undefined, () => {
                  setEditing(undefined);
                  changed(projectId);
                }),
            }),
            h(ActionButton, { testID: `${at}:delete:keep`, label: 'Keep it', tone: 'secondary', disabled: busy, onPress: () => setEditing(undefined) }),
          ),
        )
      : null,
    mine === undefined
      ? h(
          Row,
          null,
          h(ActionButton, {
            testID: `${at}:edit`,
            label: 'Edit',
            tone: 'secondary',
            disabled: busy,
            onPress: () => {
              clear();
              setText(note.text);
              setEditing(`edit:${note.note_id}`);
            },
          }),
          h(ActionButton, {
            testID: `${at}:delete`,
            label: 'Delete',
            tone: 'secondary',
            disabled: busy,
            onPress: () => {
              clear();
              setEditing(`delete:${note.note_id}`);
            },
          }),
        )
      : null,
    h(RunLine, { testID: `${at}:status`, state }),
  );
}

function ProjectNotes({ base, project, reload }: { base: string; project: Project; reload: () => void }): unknown {
  const { primitives: P } = useKit();
  const kit = useProjectKit();
  const [editing, setEditing] = useState<string | undefined>(undefined);
  const nowS = Math.floor((kit?.now?.() ?? Date.now()) / 1000);
  const notes = notesNewestFirst(project.notes);
  if (notes.length === 0) return h(Text, { testID: `${base}:notes:none`, text: 'No notes yet.' });
  return h(
    P.View as never,
    { testID: `${base}:notes:list` },
    notes.map((note, i) => h(NoteItem, { key: note.note_id, base, projectId: project.project_id, note, last: i === notes.length - 1, nowS, editing, setEditing, reload })),
  );
}

// ---------------------------------------------------------------------------
// ProjectCard

/** One of ProjectCard's parts on the app's project page: the card's own components, by ID. */
function ProjectPart({ projectId, testID, part }: { projectId: string; testID: string; part: 'controls' | 'notes' }): unknown {
  const kit = useProjectKit();
  const data = useProject(kit, projectId);
  if (!kit) return null;
  if (!data.data) return h(Text, { text: data.error, tone: 'error' });
  if (data.gone && part === 'controls') return null;
  return part === 'controls' ? h(ProjectControls, { base: testID, project: data.data, reload: data.reload }) : h(ProjectNotes, { base: testID, project: data.data, reload: data.reload });
}

/** ProjectCard's controls (Rename, Archive, Export, Delete), for the app's project page. */
export function ProjectControlsPart({ projectId, testID }: { projectId: string; testID: string }): unknown {
  return h(ProjectPart, { projectId, testID, part: 'controls' });
}

/** ProjectCard's notes with Edit and Delete, for the app's project page. */
export function ProjectNotesPart({ projectId, testID }: { projectId: string; testID: string }): unknown {
  return h(ProjectPart, { projectId, testID, part: 'notes' });
}

function Group({ testID, label, lines }: { testID: string; label: string; lines: string[] }): unknown {
  const { primitives: P } = useKit();
  const styles = useCardStyles();
  if (lines.length === 0) return null;
  return h(
    P.View as never,
    { testID, style: { gap: 2 } },
    h(P.Text as never, { style: styles.label }, label),
    lines.map((line, i) => h(P.Text as never, { key: i, style: styles.detail }, line)),
  );
}

const SHOWN = 3;

const ProjectCardView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P, humanOnly } = useKit();
  const kit = useProjectKit();
  const styles = useCardStyles();
  const projectId = idProp(props, 'projectId');
  const data = useProject(kit, projectId);
  if (!humanOnly || !kit || !projectId) return h(Unavailable, { node, props, what: 'This project' });
  const base = testIdOf(node);
  const project = data.data;
  if (data.attention) {
    return h(
      P.View as never,
      layoutProps(node, props, { ...styles.card, gap: SPACE.s }),
      h(P.Text as never, { testID: `${base}:name`, style: styles.title, role: 'header' }, data.attention.name ?? 'Project'),
      h(Text, { testID: `${base}:attention`, text: NEEDS_ATTENTION_MARK, tone: 'error' }),
      h(Text, { testID: `${base}:attention:words`, text: needsAttentionWords(data.attention.problem), tone: 'text' }),
      h(ActionButton, { testID: `${base}:again`, label: 'Try again', tone: 'secondary', onPress: () => data.reload() }),
    );
  }
  if (!project) {
    return h(P.View as never, layoutProps(node, props, styles.card), h(P.Text as never, { style: styles.title, role: 'header' }, 'Project'), h(Text, { text: data.error, tone: 'error' }));
  }
  const nowS = Math.floor((kit.now?.() ?? Date.now()) / 1000);
  const updated = agoOf(project.updated_at, nowS);
  const summary = [project.status === 'archived' ? 'Archived' : undefined, sizeLabel(project.bytes_total), updated ? `Updated ${updated}` : undefined].filter(Boolean).join(' · ');
  const designs = project.designs.flatMap(d => [
    `${d.name} · ${designStateText(d.state)}`,
    ...[...d.versions]
      .sort((a, b) => b.version - a.version)
      .slice(0, SHOWN)
      .map(v => `  Version ${v.version} · ${versionStateText(v.state)}${v.change_summary ? ` · ${v.change_summary}` : ''}`),
  ]);
  const files = filesByRole(project).map(g => {
    const more = g.files.length > SHOWN ? ` and ${g.files.length - SHOWN} more` : '';
    return `${g.label}: ${g.files.slice(0, SHOWN).map(f => f.name).join(', ')}${more}`;
  });
  const jobs = [...project.jobs]
    .sort((a, b) => Date.parse(b.updated_at) - Date.parse(a.updated_at))
    .slice(0, SHOWN)
    .map(j => [j.name, j.printer_name ?? 'Removed printer', stateText(j.state)].join(' · '));
  return h(
    P.View as never,
    layoutProps(node, props, { ...styles.card, gap: SPACE.m }),
    h(P.Text as never, { testID: `${base}:name`, style: styles.title, role: 'header' }, project.name),
    h(Text, { testID: `${base}:summary`, text: summary }),
    data.error ? h(Text, { text: data.error, tone: 'error' }) : null,
    h(Group, { testID: `${base}:designs`, label: 'Designs', lines: designs }),
    h(Group, { testID: `${base}:files`, label: 'Files', lines: files }),
    h(Group, { testID: `${base}:jobs`, label: 'Print jobs', lines: jobs }),
    h(P.View as never, { style: { gap: 2 } }, h(P.Text as never, { style: styles.label }, 'Notes'), h(ProjectNotes, { base, project, reload: data.reload })),
    h(ProjectControls, { base, project, reload: data.reload }),
  );
};

// ---------------------------------------------------------------------------
// ProjectImportCard

const ProjectImportCardView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P, humanOnly } = useKit();
  const kit = useProjectKit();
  const styles = useCardStyles();
  const fileId = idProp(props, 'fileId');
  const [file, setFile] = useState<{ name: string; size: number } | undefined>(undefined);
  const [error, setError] = useState<string | undefined>(undefined);
  const [imported, setImported] = useState<string | undefined>(undefined);
  const { state, run } = useRun();
  useEffect(() => {
    if (!kit || !fileId) return undefined;
    let live = true;
    kit.api.getUploadedFile(fileId).then(
      f => live && setFile({ name: f.name, size: f.size_bytes }),
      () => live && setError('Could not read this file from Refab.'),
    );
    return () => {
      live = false;
    };
  }, [kit, fileId]);
  if (!humanOnly || !kit || !fileId) return h(Unavailable, { node, props, what: 'Importing a project' });
  const base = testIdOf(node);
  return h(
    P.View as never,
    layoutProps(node, props, { ...styles.card, gap: SPACE.s }),
    h(P.Text as never, { style: styles.title, role: 'header' }, 'Import a project'),
    file ? h(Text, { testID: `${base}:file`, text: `${file.name} · ${sizeLabel(file.size)}`, tone: 'text' }) : null,
    h(Text, { text: error, tone: 'error' }),
    imported
      ? h(Text, { testID: `${base}:imported`, text: `Imported as “${imported}”. It is in Projects; nothing in it is approved for printing until you approve it here.`, tone: 'text', live: true })
      : h(ActionButton, {
          testID: `${base}:import`,
          label: 'Import',
          tone: 'primary',
          disabled: state.phase === 'busy' || !file,
          onPress: event =>
            run(event, 'importProject', { fileId }, () => undefined, result => {
              const name = result && typeof result === 'object' ? (result as { name?: unknown }).name : undefined;
              setImported(typeof name === 'string' ? name : 'a new project');
              kit.onChanged?.(undefined);
            }),
        }),
    h(RunLine, { testID: `${base}:status`, state }),
  );
};

// ---------------------------------------------------------------------------
// ComputeTierCard

function pinKey(tier: PinnedTier): 'none' | 'other_gpu' | 'cpu' {
  return tier ?? 'none';
}

const ComputeTierCardView: ViewComponent = ({ node, props }: ViewProps) => {
  const { primitives: P, humanOnly } = useKit();
  const kit = useComputeKit();
  const styles = useCardStyles();
  const [status, setStatus] = useState<ComputeStatus | undefined>(undefined);
  const [error, setError] = useState<string | undefined>(undefined);
  const [round, setRound] = useState(0);
  const { state, run } = useRun(failureWords);
  useEffect(() => {
    if (!kit) return undefined;
    let live = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    kit.api.getCompute().then(
      s => {
        if (!live) return;
        setStatus(s);
        setError(undefined);
        if (s.detecting) timer = setTimeout(() => live && setRound(r => r + 1), kit.pollMs ?? COMPUTE_POLL_MS);
      },
      () => live && setError('Could not read the scan tier from Refab.'),
    );
    return () => {
      live = false;
      if (timer !== undefined) clearTimeout(timer);
    };
  }, [kit, round]);
  if (!humanOnly || !kit) return h(Unavailable, { node, props, what: 'The scan tier' });
  const base = testIdOf(node);
  const busy = state.phase === 'busy';
  const after = (result: unknown): void => {
    if (result && typeof result === 'object' && 'detected_tier' in result) setStatus(result as ComputeStatus);
    setRound(r => r + 1);
  };
  const gpu = status?.gpu;
  const vram = gpu?.vram_mb ? ` · ${Math.round((gpu.vram_mb / 1024) * 10) / 10} GB` : '';
  const pinnedBelow = status && status.effective_tier !== status.detected_tier;
  return h(
    P.View as never,
    layoutProps(node, props, { ...styles.card, gap: SPACE.s }),
    h(P.Text as never, { style: styles.title, role: 'header' }, 'Scans on this PC'),
    h(Text, { text: error, tone: 'error' }),
    status
      ? h(
          P.View as never,
          { style: { gap: SPACE.s } },
          status.detecting ? h(Text, { testID: `${base}:detecting`, text: 'Checking this PC’s graphics…', live: true }) : null,
          h(Text, { testID: `${base}:tier`, text: TIER_WORDS[status.effective_tier], tone: 'text' }),
          pinnedBelow ? h(Text, { testID: `${base}:limited`, text: `Limited by your choice below. This PC could do: ${TIER_WORDS[status.detected_tier].toLowerCase()}.` }) : null,
          h(Text, { testID: `${base}:gpu`, text: gpu ? `${gpu.name}${vram}` : 'No graphics card found' }),
          h(Text, { testID: `${base}:firewall`, text: firewallWords(status.firewall) }),
          h(Text, {
            testID: `${base}:engine`,
            text: status.engine_pack.installed
              ? `Scan engine${status.engine_pack.version ? ` ${status.engine_pack.version}` : ''}`
              : 'The scan engine is not added: add it from the Refab app on the PC.',
          }),
          h(Text, { text: 'Most this PC may use for scans', tone: 'label' }),
          h(
            P.View as never,
            { role: 'radiogroup', accessibilityLabel: 'Most this PC may use for scans', style: { gap: 6 } },
            pinChoices(status).map(tier => {
              const key = pinKey(tier);
              const on = status.pinned_tier === tier;
              return h(
                P.Pressable as never,
                {
                  key,
                  testID: `${base}:pin:${key}`,
                  role: 'radio',
                  accessibilityLabel: PIN_WORDS[key],
                  accessibilityState: { checked: on, disabled: busy },
                  disabled: busy,
                  style: pressable(on ? styles.optionOn : styles.option),
                  onPress: (event: PressEventLike) => {
                    if (on) return;
                    run(event, 'setComputePin', { tier }, () => 'Saved.', after);
                  },
                },
                h(P.Text as never, { style: styles.text }, PIN_WORDS[key]),
              );
            }),
          ),
          h(ActionButton, {
            testID: `${base}:detect`,
            label: 'Detect again',
            tone: 'secondary',
            disabled: busy || status.detecting,
            onPress: event => run(event, 'detectCompute', {}, () => undefined, after),
          }),
        )
      : null,
    h(RunLine, { testID: `${base}:status`, state }),
  );
};

/** Views of the project and scan tier cards, by component type (registered with the Refab catalog's). */
export const projectViews: Readonly<Record<string, ViewComponent>> = {
  ProjectCard: ProjectCardView,
  ProjectImportCard: ProjectImportCardView,
  ComputeTierCard: ComputeTierCardView,
};
