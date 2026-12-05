// Saved projects and the PC's scan tier in the chat (projects.md;
// photos-to-cad.md, "Compute tiers"; app-socket.md, "Cards"): what
// ProjectCard, ProjectImportCard and ComputeTierCard read from the Refab API
// and the person's changes they make.
//
// The cards take only IDs from the Assistant (ComputeTierCard none at all).
// Everything they show is read here over the person's paired connection.
// Every change (rename, archive, export, delete, a note's edit or delete, an
// import, the pin, detect again) is a human-only function that runs through
// HumanOnlyGate from a tap; a name or a note's text is typed in the card,
// never an argument an agent message could carry. An export is downloaded
// over the pinned connection into a file on the phone and handed to the
// share sheet; it never passes through the socket or the Assistant.

import type { ComputeStatus, PinnedTier } from '@refab/client/api/compute';
import type { Project } from '@refab/client/api/projects';

export type { ComputeStatus, PinnedTier, Project };

/** An uploaded file, as ProjectImportCard shows it (`GET /v1/files/{file_id}`). */
export interface UploadedFileInfo {
  file_id: string;
  name: string;
  size_bytes: number;
}

/** A project's `.refab` export, downloaded into the app's own cache folder. */
export interface ExportedFile {
  /** The local `file://` URI. */
  uri: string;
  name: string;
  bytes: number;
}

/** Reads and the person's changes for the project cards, over the paired connection. */
export interface ProjectApi {
  getProject(projectId: string): Promise<Project>;
  getUploadedFile(fileId: string): Promise<UploadedFileInfo>;
  /** A photo or render as a `data:` URI for an Image, bounded in size. */
  pictureUri(fileId: string): Promise<string>;
  // The person's changes: called only by HumanOnlyGate.
  renameProject(projectId: string, name: string): Promise<void>;
  setProjectArchived(projectId: string, archived: boolean): Promise<void>;
  deleteProject(projectId: string): Promise<void>;
  editProjectNote(projectId: string, noteId: string, text: string): Promise<void>;
  deleteProjectNote(projectId: string, noteId: string): Promise<void>;
  /** Imports an uploaded `.refab`; answers the new project. */
  importProject(fileId: string): Promise<{ project_id: string; name: string }>;
  /** Downloads the project's `.refab` over the pinned connection into a local file. */
  exportProject(projectId: string, name: string): Promise<ExportedFile>;
}

export interface ProjectKit {
  api: ProjectApi;
  /** Opens Android's share sheet with a downloaded file; absent where the phone has none (Export then says so). */
  share?: (file: ExportedFile) => Promise<void>;
  /** Milliseconds since the epoch, for `2 h ago`; `Date.now` by default. */
  now?: () => number;
  /** Told after a person's change succeeded (the project's ID; none for an import), so the app reads again. */
  onChanged?: (projectId: string | undefined) => void;
}

/** The scan tier's reads and the person's two changes (`jobs-api.md`, "Designs"). */
export interface ComputeApi {
  getCompute(): Promise<ComputeStatus>;
  // The person's changes: called only by HumanOnlyGate.
  setComputePin(tier: PinnedTier): Promise<ComputeStatus>;
  detectCompute(): Promise<ComputeStatus>;
}

export interface ComputeKit {
  api: ComputeApi;
  /** How often the card reads the status again while the PC detects; 3000 ms by default. */
  pollMs?: number;
}

/** A project's name: 1–64 characters once trimmed (projects.md). */
export const PROJECT_NAME_MAX = 64;
/** A note: 1–1000 characters (projects.md, "Notes"). */
export const NOTE_MAX = 1000;
/** The largest export the phone downloads: the server's own limit (`export_too_large`). */
export const EXPORT_MAX_BYTES = 4 * 1024 * 1024 * 1024;

/** The `.refab` file's name for a project: its name with the extension. */
export function exportFileName(projectName: string): string {
  const base = projectName.trim().replace(/[^A-Za-z0-9 _.-]/g, '_').replace(/^\.+/, '').slice(0, 64).trim();
  return `${base.length > 0 ? base : 'project'}.refab`;
}
