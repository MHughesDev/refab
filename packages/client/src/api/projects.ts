// Saved projects as the server's API shows them (projects.md, "The
// manifest" and "HTTP API"; ADR-0033): the list's summaries, a project with
// its designs, files, print jobs and notes, and the bodies of the person's
// note routes. Shared by the phone's Projects screens and the Windows app.
// Reading takes `view`; adding, editing and deleting a note is a person's
// own route (an agent credential gets `403 human_only`).

/** A project's state: a person archives one to tidy the list. */
export type ProjectStatus = 'active' | 'archived';

/** Which projects `GET /v1/projects` lists. */
export type ProjectListStatus = ProjectStatus | 'all';

/** Where a file sits in the project folder, by what it is. */
export type ProjectFileRole = 'photo' | 'scan' | 'cad' | 'model' | 'gcode' | 'render' | 'file';

export const PROJECT_FILE_ROLES: readonly ProjectFileRole[] = ['photo', 'scan', 'cad', 'model', 'gcode', 'render', 'file'];

/** `{kind, id}`: `tray`, `phone:<id>`, `agt_…`, or `null` for the system. */
export interface ProjectActor {
  kind: 'person' | 'agent' | 'system';
  id: string | null;
}

/** One project in `GET /v1/projects`: the counts as numbers. */
export interface ProjectSummary {
  project_id: string;
  name: string;
  status: ProjectStatus;
  designs: number;
  files: number;
  jobs: number;
  notes: number;
  bytes_total: number;
  /** The latest `iso` render, or `null`. */
  thumbnail_file_id: string | null;
  /** RFC 3339 UTC. */
  updated_at: string;
  /** Its folder no longer passes its checks (projects.md, "Needs attention"); `null` otherwise (absent from a server before G-06). */
  needs_attention?: ProjectAttention | null;
}

/** Why a project needs attention: the first problem, a short plain line from the server. */
export interface ProjectAttention {
  problem: string;
}

/** The plain mark a project that needs attention carries in every list and on its page. */
export const NEEDS_ATTENTION_MARK = 'Needs attention';

/**
 * What to tell the person about a project that needs attention, and what to
 * do (projects.md, "Needs attention": opening it again is the re-read).
 * Never an ID, a path or a code.
 */
export function needsAttentionWords(problem: string | undefined): string {
  const why = (problem ?? '').trim().replace(/\.+$/, '');
  const read = why ? `Refab could not read this project's folder on the PC: ${why}.` : "Refab could not read this project's folder on the PC.";
  return `${read} Put back what was changed in the folder (or restore it from a backup), then open the project again. Refab also checks it every time it starts.`;
}

/** A project read refused because it needs attention: its ID, its name and the problem (`409 project_needs_attention`). */
export interface AttentionRefusal {
  project_id?: string;
  name?: string;
  problem: string;
}

/**
 * The refusal's facts when a project read or change was refused
 * `project_needs_attention` (a RefabApiError, whose `details.detail` holds
 * `{project_id, name, needs_attention: {problem}}`); undefined for any other
 * failure.
 */
export function attentionOf(e: unknown): AttentionRefusal | undefined {
  if (!e || typeof e !== 'object' || (e as { code?: unknown }).code !== 'project_needs_attention') return undefined;
  const details = (e as { details?: unknown }).details;
  const detail = details && typeof details === 'object' ? (details as { detail?: unknown }).detail : undefined;
  const d = detail && typeof detail === 'object' ? (detail as { project_id?: unknown; name?: unknown; needs_attention?: unknown }) : {};
  const na = d.needs_attention && typeof d.needs_attention === 'object' ? (d.needs_attention as { problem?: unknown }) : {};
  return {
    project_id: typeof d.project_id === 'string' ? d.project_id : undefined,
    name: typeof d.name === 'string' ? d.name : undefined,
    problem: typeof na.problem === 'string' ? na.problem : '',
  };
}

export interface ProjectVersion {
  version: number;
  version_id: string;
  state: 'building' | 'built' | 'build_failed' | 'approved';
  change_summary: string;
  /** The path of its `design.json` inside the project folder; for reading only. */
  document: string;
  created_by: ProjectActor;
  created_at: string;
  approved: { by: string; at: string } | null;
}

export type ProjectDesignState =
  | 'created'
  | 'capturing'
  | 'reconstructing'
  | 'cleaning'
  | 'intake'
  | 'modeling'
  | 'review'
  | 'approved'
  | 'failed'
  | 'abandoned';

export interface ProjectDesign {
  design_id: string;
  name: string;
  source: 'description' | 'photos' | 'model';
  state: ProjectDesignState;
  versions: ProjectVersion[];
}

export interface ProjectFile {
  file_id: string;
  role: ProjectFileRole;
  /** Inside the project folder (`photos/<design_id>/0001.jpg`); for reading only, never an input. */
  path: string;
  sha256: string;
  bytes: number;
  media_type: string;
  created_by: ProjectActor;
  created_at: string;
  from: {
    kind: 'upload' | 'capture' | 'scan' | 'design_version' | 'slice';
    design_id: string | null;
    version: number | null;
    job_id: string | null;
  };
}

/** A print job made from the project, as the jobs table holds it now. */
export interface ProjectJob {
  job_id: string;
  name: string;
  printer_id: string;
  /** `null` when the printer was removed (or, for an agent, is outside its allow-list). */
  printer_name: string | null;
  state: string;
  design_id: string | null;
  version: number | null;
  piece: number | null;
  gcode_file_id: string | null;
  created_at: string;
  updated_at: string;
}

export interface ProjectNote {
  note_id: string;
  /** A person (the tray or a paired phone, with its name) or an agent (its grant, with its name). */
  author: { kind: 'person' | 'agent'; id: string; name: string };
  /** 1–1000 characters: a fact, never a secret or an instruction. */
  text: string;
  /** Came in with an imported project. */
  imported: boolean;
  created_at: string;
  updated_at: string;
}

/** `GET /v1/projects/{project_id}`: the manifest's fields and the folder's size. */
export interface Project {
  schema_version: number;
  project_id: string;
  name: string;
  status: ProjectStatus;
  created_at: string;
  updated_at: string;
  imported_from: { project_id: string; exported_at: string } | null;
  designs: ProjectDesign[];
  files: ProjectFile[];
  jobs: ProjectJob[];
  notes: ProjectNote[];
  bytes_total: number;
}

/** At most this many characters in a note (projects.md, "Notes"). */
export const NOTE_MAX_CHARS = 1000;

export interface ProjectsResponse {
  projects: ProjectSummary[];
}

export interface ProjectResponse {
  project: Project;
}

export interface ProjectFilesResponse {
  files: ProjectFile[];
}

/** The body of `PATCH /v1/projects/{project_id}`: a person's rename, archive or unarchive. */
export interface ProjectChangeRequest {
  name?: string;
  status?: ProjectStatus;
}

/** At most this many characters in a project's name (projects.md, "What a project holds"). */
export const PROJECT_NAME_MAX_CHARS = 64;

/** The body of `POST …/notes` and `PATCH …/notes/{note_id}`. */
export interface NoteRequest {
  text: string;
}

export interface NoteResponse {
  note: ProjectNote;
}

export interface DeletedResponse {
  deleted: true;
}
