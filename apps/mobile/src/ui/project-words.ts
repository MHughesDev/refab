// What the Projects screens say (app-ui.md, "Projects" and "Design"): the
// list in its order, each project's one line, its files grouped by role and
// named in plain words, and design, version and note words. Never an ID, a
// state name or a code: a file the server named after an ID is called by
// what it is.

import type {
  Project,
  ProjectDesign,
  ProjectFile,
  ProjectFileRole,
  ProjectNote,
  ProjectSummary,
  ProjectVersion,
} from '../api/projects.ts';
import { agoLabel } from '../status/strip.ts';

/** RFC 3339 → seconds since the epoch, or undefined. */
export function secondsOf(at: string | undefined): number | undefined {
  const ms = at ? Date.parse(at) : NaN;
  return Number.isFinite(ms) ? Math.floor(ms / 1000) : undefined;
}

/** `2 h ago`, or undefined for a time that does not parse. */
export function agoOf(at: string | undefined, nowS: number): string | undefined {
  const s = secondsOf(at);
  return s === undefined ? undefined : agoLabel(s, nowS);
}

/** The Projects screen: active projects, then archived, each most recently updated first. */
export function orderProjects(list: readonly ProjectSummary[]): { active: ProjectSummary[]; archived: ProjectSummary[] } {
  const newest = (a: ProjectSummary, b: ProjectSummary): number => (secondsOf(b.updated_at) ?? 0) - (secondsOf(a.updated_at) ?? 0);
  return {
    active: list.filter(p => p.status !== 'archived').sort(newest),
    archived: list.filter(p => p.status === 'archived').sort(newest),
  };
}

function count(n: number, one: string, many: string): string | undefined {
  return n > 0 ? `${n} ${n === 1 ? one : many}` : undefined;
}

/** A project's row: `2 designs · 14 files · 3 notes · 2 h ago`. */
export function projectLine(p: ProjectSummary, nowS: number): string {
  const parts = [count(p.designs, 'design', 'designs'), count(p.files, 'file', 'files'), count(p.notes, 'note', 'notes'), count(p.jobs, 'print', 'prints')].filter(Boolean);
  return [parts.length > 0 ? parts.join(' · ') : 'Empty', agoOf(p.updated_at, nowS)].filter(Boolean).join(' · ');
}

/** The menu's line for Projects: `5 saved`. */
export function projectsCount(list: readonly ProjectSummary[] | null): string | undefined {
  if (!list) return undefined;
  const active = list.filter(p => p.status !== 'archived').length;
  return active === 0 ? 'None yet' : `${active} saved`;
}

/** `2.4 MB`, `81 KB`, `512 B`. */
export function sizeLabel(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 1000) return `${Math.max(0, Math.round(bytes || 0))} B`;
  const units = ['KB', 'MB', 'GB'];
  let v = bytes / 1000;
  let i = 0;
  while (v >= 1000 && i < units.length - 1) {
    v /= 1000;
    i++;
  }
  return `${v >= 10 ? Math.round(v) : Math.round(v * 10) / 10} ${units[i]}`;
}

/** The file groups of a project page, in this order. */
export const ROLE_GROUPS: readonly { role: ProjectFileRole; label: string }[] = [
  { role: 'photo', label: 'Photos' },
  { role: 'render', label: 'Renders' },
  { role: 'model', label: 'Models' },
  { role: 'cad', label: 'CAD' },
  { role: 'gcode', label: 'G-code' },
  { role: 'scan', label: 'Scans' },
  { role: 'file', label: 'Other files' },
];

/** What a file of this role is, when it has no better name. */
const ROLE_WORD: Record<ProjectFileRole, string> = {
  photo: 'Photo',
  render: 'Render',
  model: 'Model',
  cad: 'CAD file',
  gcode: 'G-code',
  scan: 'Scan',
  file: 'File',
};

/** The files the server makes, by name (projects.md, "The project folder"). */
const MADE: Record<string, string> = {
  'raw.ply': 'Raw scan',
  'cameras.json': 'Camera positions',
  'markers.json': 'Scale markers',
  'clean.stl': 'Cleaned scan',
  'cad_mesh.stl': 'Scan for CAD',
  'design.json': 'Design',
  'part.step': 'STEP',
  'part.stl': 'STL',
  'part.3mf': '3MF',
  'plate.3mf': 'Plate',
  'preview.glb': '3D preview',
};

/** A Refab ID anywhere in a name (`job_01J…`): such a name is not shown. */
const HAS_ID = /[a-z]{3}_[0-7][0-9A-HJKMNP-TV-Z]{25}/;

const capital = (s: string): string => s.charAt(0).toUpperCase() + s.slice(1);

/** One file in plain words: `Photo 1`, `Control knob v1 · STL`, `Control knob v1 · G-code`, or an upload's own name. */
export function fileName(file: ProjectFile, project: Pick<Project, 'designs' | 'jobs'>): string {
  const base = file.path.split('/').at(-1) ?? '';
  if (file.from.kind === 'upload') return HAS_ID.test(base) ? ROLE_WORD[file.role] : base;
  const design = project.designs.find(d => d.design_id === file.from.design_id)?.name;
  const owner = design ? (file.from.version ? `${design} v${file.from.version}` : design) : undefined;
  let what: string;
  const photo = /^0*(\d+)\.[A-Za-z0-9]+$/.exec(base);
  const piece = /^piece_(\d+)\.[A-Za-z0-9]+$/.exec(base);
  const view = /^([a-z]+)\.png$/.exec(base);
  if (file.role === 'photo' && photo) return `Photo ${photo[1]}`;
  if (file.role === 'gcode') {
    const job = project.jobs.find(j => j.job_id === file.from.job_id)?.name;
    return job ? `${job} · G-code` : owner ? `${owner} · G-code` : 'G-code';
  }
  if (MADE[base]) what = MADE[base];
  else if (piece) what = `Piece ${piece[1]}`;
  else if (file.role === 'render' && view) what = `${capital(view[1])} view`;
  else what = HAS_ID.test(base) ? ROLE_WORD[file.role] : base;
  return owner ? `${owner} · ${what}` : what;
}

/** A project's files by role, in the page's order; empty roles left out. */
export function filesByRole(project: Pick<Project, 'designs' | 'jobs' | 'files'>): { role: ProjectFileRole; label: string; files: { file: ProjectFile; name: string }[] }[] {
  return ROLE_GROUPS.map(g => ({
    ...g,
    files: project.files.filter(f => f.role === g.role).map(file => ({ file, name: fileName(file, project) })),
  })).filter(g => g.files.length > 0);
}

const DESIGN_WORDS: Record<ProjectDesign['state'], string> = {
  created: 'New',
  capturing: 'Taking photos',
  reconstructing: 'Building the scan',
  cleaning: 'Cleaning the scan',
  intake: 'Needs your answers',
  modeling: 'Modelling',
  review: 'Ready for review',
  approved: 'Approved',
  failed: 'Failed',
  abandoned: 'Stopped',
};

export function designStateText(state: string): string {
  return DESIGN_WORDS[state as ProjectDesign['state']] ?? 'In progress';
}

const VERSION_WORDS: Record<ProjectVersion['state'], string> = {
  building: 'Building',
  built: 'Built',
  build_failed: 'Build failed',
  approved: 'Approved for printing',
};

export function versionStateText(state: string): string {
  return VERSION_WORDS[state as ProjectVersion['state']] ?? 'In progress';
}

/** A note's line: `Pixel 8 · 2 h ago`, `Refab Assistant · 1 d ago · Imported`. */
export function noteLine(note: ProjectNote, nowS: number): string {
  return [note.author.name || (note.author.kind === 'agent' ? 'An agent' : 'You'), agoOf(note.created_at, nowS), note.imported ? 'Imported' : undefined].filter(Boolean).join(' · ');
}

/** Newest note first (the server sends them in the manifest's order). */
export function notesNewestFirst(notes: readonly ProjectNote[]): ProjectNote[] {
  return [...notes].sort((a, b) => (secondsOf(b.created_at) ?? 0) - (secondsOf(a.created_at) ?? 0));
}

/** What `Ask about this project` puts in the composer. */
export function askAboutProject(name: string): string {
  return `${name}: `;
}
