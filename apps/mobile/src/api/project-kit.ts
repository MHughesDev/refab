// The project cards' and the scan tier card's API for the app (the renderer's
// `ProjectApi` and `ComputeApi`) over the person's paired connection: the
// shared client's JSON calls through the pinned transport, and the pinned
// module's bounded download for a photo, a render and a project's export.
// Every change here is called only by the renderer's HumanOnlyGate, from a
// person's tap on ProjectCard, ProjectImportCard or ComputeTierCard; nothing
// goes to the app socket or the Assistant.
//
//   const projects = createProjectKit({ client, downloader, share, now });
//   new RefabA2uiSession({ agent, humanOnlyApi, openUrl, projects, compute: { api: new RefabComputeApi(client) } });

import { EXPORT_MAX_BYTES, exportFileName } from '#a2ui';
import type { ComputeApi, ComputeStatus, ExportedFile, PinnedTier, Project, ProjectApi, ProjectKit, UploadedFileInfo } from '#a2ui';
import type { PinnedDownloader } from '../capture/downloader.ts';
import type { RefabClient } from './client.ts';
import type { PinnedFileDownloader } from './file-download.ts';

/** The largest photo or render the Projects screens and cards show. */
export const PICTURE_MAX_BYTES = 8 * 1024 * 1024;

function seg(id: string): string {
  return encodeURIComponent(id);
}

function hasFileDownloads(d: PinnedDownloader | undefined): d is PinnedFileDownloader {
  return !!d && typeof (d as Partial<PinnedFileDownloader>).downloadToFile === 'function';
}

export class RefabProjectApi implements ProjectApi {
  private readonly client: RefabClient;
  private readonly downloader?: PinnedDownloader;

  constructor(client: RefabClient, downloader?: PinnedDownloader) {
    this.client = client;
    this.downloader = downloader;
  }

  /** True when this phone can read pictures over the pinned module. */
  get canReadPictures(): boolean {
    return !!this.downloader;
  }

  /** True when this phone can download an export into a file. */
  get canExport(): boolean {
    return hasFileDownloads(this.downloader);
  }

  getProject(projectId: string): Promise<Project> {
    return this.client.getProject(projectId);
  }

  async getUploadedFile(fileId: string): Promise<UploadedFileInfo> {
    const f = await this.client.getFile(fileId);
    return { file_id: f.file_id, name: f.name, size_bytes: f.size_bytes };
  }

  async pictureUri(fileId: string): Promise<string> {
    if (!this.downloader) throw new Error('This phone cannot read pictures from the PC.');
    const base64 = await this.client.downloadBase64(this.downloader, `/v1/files/${seg(fileId)}/content`, PICTURE_MAX_BYTES);
    // Photos are JPEG and renders PNG; an Image reads either from its bytes.
    const jpeg = base64.startsWith('/9j/');
    return `data:image/${jpeg ? 'jpeg' : 'png'};base64,${base64}`;
  }

  // --- The person's changes (HumanOnlyGate only) -----------------------------------

  async renameProject(projectId: string, name: string): Promise<void> {
    await this.client.renameProject(projectId, name);
  }

  async setProjectArchived(projectId: string, archived: boolean): Promise<void> {
    await this.client.setProjectArchived(projectId, archived);
  }

  deleteProject(projectId: string): Promise<void> {
    return this.client.deleteProject(projectId);
  }

  async editProjectNote(projectId: string, noteId: string, text: string): Promise<void> {
    await this.client.editProjectNote(projectId, noteId, text);
  }

  deleteProjectNote(projectId: string, noteId: string): Promise<void> {
    return this.client.deleteProjectNote(projectId, noteId);
  }

  async importProject(fileId: string): Promise<{ project_id: string; name: string }> {
    const p = await this.client.importProject(fileId);
    return { project_id: p.project_id, name: p.name };
  }

  async exportProject(projectId: string, name: string): Promise<ExportedFile> {
    if (!hasFileDownloads(this.downloader)) throw new Error('This phone cannot download a project.');
    const fileName = exportFileName(name);
    const { uri, bytes } = await this.client.downloadToFile(this.downloader, `/v1/projects/${seg(projectId)}/export`, fileName, EXPORT_MAX_BYTES);
    return { uri, name: fileName, bytes };
  }
}

/** The project cards' kit: the API, and the share sheet where this phone can download an export. */
export function createProjectKit(options: {
  client: RefabClient;
  downloader?: PinnedDownloader;
  share?: (file: ExportedFile) => Promise<void>;
  now?: () => number;
  onChanged?: (projectId: string | undefined) => void;
}): ProjectKit & { api: RefabProjectApi } {
  const api = new RefabProjectApi(options.client, options.downloader);
  return { api, share: api.canExport ? options.share : undefined, now: options.now, onChanged: options.onChanged };
}

export class RefabComputeApi implements ComputeApi {
  private readonly client: RefabClient;

  constructor(client: RefabClient) {
    this.client = client;
  }

  getCompute(): Promise<ComputeStatus> {
    return this.client.getCompute();
  }

  setComputePin(tier: PinnedTier): Promise<ComputeStatus> {
    return this.client.setComputePin(tier);
  }

  detectCompute(): Promise<ComputeStatus> {
    return this.client.detectCompute();
  }
}
