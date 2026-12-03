// The Projects page's rules (desktop-app.md, "As built (P1-16): Projects"):
// which version may be approved for printing, which files the 3D view can
// draw and which it opens on, and the server's routes the page uses.

import type { Project, ProjectDesign, ProjectFile, ProjectNote, ProjectVersion, ProjectStatus } from "@refab/client";
import type { TrayApi } from "../api";
import { WindowApi, createWindowTransport } from "../server";
import { secondsOf } from "./words";

/** A design's latest version (the highest number), or undefined. */
export function latestVersion(design: Pick<ProjectDesign, "versions">): ProjectVersion | undefined {
  return design.versions.reduce<ProjectVersion | undefined>((best, v) => (!best || v.version > best.version ? v : best), undefined);
}

/**
 * Whether `Approve for printing` shows on this version: only the design's
 * latest version, only while it is built and the design is in review
 * (jobs-api.md, "Designs": the server refuses anything else too).
 */
export function canApprove(design: Pick<ProjectDesign, "state" | "versions">, version: Pick<ProjectVersion, "version" | "state">): boolean {
  const latest = latestVersion(design);
  return design.state === "review" && version.state === "built" && latest !== undefined && latest.version === version.version;
}

/** What the 3D view can draw. */
export type ModelKind = "stl" | "3mf";

export function modelKind(file: Pick<ProjectFile, "path">): ModelKind | null {
  const p = file.path.toLowerCase();
  if (p.endsWith(".stl")) return "stl";
  if (p.endsWith(".3mf")) return "3mf";
  return null;
}

/** The project's files the 3D view can draw: models and scans, STL or 3MF. */
export function viewables(project: Pick<Project, "files">): ProjectFile[] {
  return project.files.filter((f) => (f.role === "model" || f.role === "scan") && modelKind(f) !== null);
}

/** The latest design version's part (its STL, else its 3MF), else the newest model. */
export function defaultViewable(project: Pick<Project, "files" | "designs">): ProjectFile | undefined {
  const all = viewables(project);
  if (all.length === 0) return undefined;
  // The newest design version that has a file to draw.
  const versions = project.designs
    .flatMap((d) => d.versions.map((v) => ({ d, v })))
    .sort((a, b) => (secondsOf(b.v.created_at) ?? 0) - (secondsOf(a.v.created_at) ?? 0) || b.v.version - a.v.version);
  const rank = (f: ProjectFile) => {
    const base = f.path.split("/").at(-1)?.toLowerCase() ?? "";
    if (base === "part.stl") return 0;
    if (base === "part.3mf") return 1;
    if (modelKind(f) === "stl") return 2;
    return 3;
  };
  for (const { d, v } of versions) {
    const files = all
      .filter((f) => f.from.kind === "design_version" && f.from.design_id === d.design_id && f.from.version === v.version)
      .sort((a, b) => rank(a) - rank(b));
    if (files[0]) return files[0];
  }
  const models = all.filter((f) => f.role === "model");
  const newest = (list: ProjectFile[]) => [...list].sort((a, b) => (secondsOf(b.created_at) ?? 0) - (secondsOf(a.created_at) ?? 0))[0];
  return newest(models) ?? newest(all);
}

const seg = encodeURIComponent;

/** The shared client plus the project routes the window's page uses. */
export class ProjectsApi extends WindowApi {
  /** A person's route: `{name}`. */
  async renameProject(projectId: string, name: string): Promise<Project> {
    return (await this.call<{ project: Project }>("PATCH", `/v1/projects/${seg(projectId)}`, { name })).project;
  }

  /** A person's route: archive or restore. */
  async setProjectStatus(projectId: string, status: ProjectStatus): Promise<Project> {
    return (await this.call<{ project: Project }>("PATCH", `/v1/projects/${seg(projectId)}`, { status })).project;
  }

  /** A person's route; `409 project_in_use` while a job or worker run is not done. */
  deleteProject(projectId: string): Promise<unknown> {
    return this.call("DELETE", `/v1/projects/${seg(projectId)}`);
  }

  async editProjectNote(projectId: string, noteId: string, text: string): Promise<ProjectNote> {
    return (await this.call<{ note: ProjectNote }>("PATCH", `/v1/projects/${seg(projectId)}/notes/${seg(noteId)}`, { text })).note;
  }

  deleteProjectNote(projectId: string, noteId: string): Promise<unknown> {
    return this.call("DELETE", `/v1/projects/${seg(projectId)}/notes/${seg(noteId)}`);
  }

  /** Human-only: approve a built version for printing (each print still asks). */
  approveDesignVersion(versionId: string): Promise<unknown> {
    return this.call("POST", `/v1/design-versions/${seg(versionId)}/approve`, {});
  }
}

export function projectsApi(tray: Pick<TrayApi, "api">): ProjectsApi {
  return new ProjectsApi(createWindowTransport(tray));
}
