// What the Projects page says (desktop-app.md, "Projects"; app-ui.md,
// "Design"): the grid's lines, each file's name in plain words, its files
// grouped by role, and design, version, note and delete words. Never an ID,
// a state name or a code: a file the server named after an ID is called by
// what it is. The phone says the same (apps/mobile/src/ui/project-words.ts);
// the small pieces are copied here, as both apps render differently.

import { agoLabel } from "@refab/client";
import type { Project, ProjectDesign, ProjectFile, ProjectFileRole, ProjectNote, ProjectSummary, ProjectVersion } from "@refab/client";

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

function count(n: number, one: string, many: string): string | undefined {
  return n > 0 ? `${n} ${n === 1 ? one : many}` : undefined;
}

/** A project card's line: `2 designs · 14 files · 3 notes`. */
export function projectLine(p: ProjectSummary): string {
  const parts = [count(p.designs, "design", "designs"), count(p.files, "file", "files"), count(p.notes, "note", "notes"), count(p.jobs, "print", "prints")].filter(Boolean);
  return parts.length > 0 ? parts.join(" · ") : "Empty";
}

/** `2.4 MB`, `81 KB`, `512 B`. */
export function sizeLabel(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 1000) return `${Math.max(0, Math.round(bytes || 0))} B`;
  const units = ["KB", "MB", "GB"];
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
  { role: "model", label: "Models" },
  { role: "scan", label: "Scans" },
  { role: "cad", label: "CAD" },
  { role: "gcode", label: "G-code" },
  { role: "render", label: "Renders" },
  { role: "photo", label: "Photos" },
  { role: "file", label: "Other files" },
];

const ROLE_WORD: Record<ProjectFileRole, string> = {
  photo: "Photo",
  render: "Render",
  model: "Model",
  cad: "CAD file",
  gcode: "G-code",
  scan: "Scan",
  file: "File",
};

/** The files the server makes, by name (projects.md, "The project folder"). */
const MADE: Record<string, string> = {
  "raw.ply": "Raw scan",
  "cameras.json": "Camera positions",
  "markers.json": "Scale markers",
  "clean.stl": "Cleaned scan",
  "cad_mesh.stl": "Scan for CAD",
  "design.json": "Design",
  "part.step": "STEP",
  "part.stl": "STL",
  "part.3mf": "3MF",
  "plate.3mf": "Plate",
  "preview.glb": "3D preview",
};

/** A Refab ID anywhere in a name (`job_01J…`): such a name is not shown. */
const HAS_ID = /[a-z]{3}_[0-7][0-9A-HJKMNP-TV-Z]{25}/;

const capital = (s: string): string => s.charAt(0).toUpperCase() + s.slice(1);

/** One file in plain words: `Photo 1`, `Control knob v1 · STL`, or an upload's own name. */
export function fileName(file: ProjectFile, project: Pick<Project, "designs" | "jobs">): string {
  const base = file.path.split("/").at(-1) ?? "";
  if (file.from.kind === "upload") return HAS_ID.test(base) ? ROLE_WORD[file.role] : base;
  const design = project.designs.find((d) => d.design_id === file.from.design_id)?.name;
  const owner = design ? (file.from.version ? `${design} v${file.from.version}` : design) : undefined;
  const photo = /^0*(\d+)\.[A-Za-z0-9]+$/.exec(base);
  const piece = /^piece_(\d+)\.[A-Za-z0-9]+$/.exec(base);
  const view = /^([a-z]+)\.png$/.exec(base);
  if (file.role === "photo" && photo) return owner ? `${owner} · Photo ${photo[1]}` : `Photo ${photo[1]}`;
  if (file.role === "gcode") {
    const job = project.jobs.find((j) => j.job_id === file.from.job_id)?.name;
    return job ? `${job} · G-code` : owner ? `${owner} · G-code` : "G-code";
  }
  let what: string;
  if (MADE[base]) what = MADE[base]!;
  else if (piece) what = `Piece ${piece[1]}`;
  else if (file.role === "render" && view) what = `${capital(view[1]!)} view`;
  else what = HAS_ID.test(base) ? ROLE_WORD[file.role] : base;
  return owner ? `${owner} · ${what}` : what;
}

export interface NamedFile {
  file: ProjectFile;
  name: string;
}

/** A project's files by role, in the page's order; empty roles left out. */
export function filesByRole(project: Pick<Project, "designs" | "jobs" | "files">): { role: ProjectFileRole; label: string; files: NamedFile[] }[] {
  return ROLE_GROUPS.map((g) => ({
    ...g,
    files: project.files
      .filter((f) => f.role === g.role)
      .map((file) => ({ file, name: fileName(file, project) }))
      .sort((a, b) => a.name.localeCompare(b.name, undefined, { numeric: true })),
  })).filter((g) => g.files.length > 0);
}

const DESIGN_WORDS: Record<ProjectDesign["state"], string> = {
  created: "New",
  capturing: "Taking photos",
  reconstructing: "Building the scan",
  cleaning: "Cleaning the scan",
  intake: "Needs your answers",
  modeling: "Modelling",
  review: "Ready for your review",
  approved: "Approved for printing",
  failed: "Failed",
  abandoned: "Stopped",
};

export function designStateText(state: string): string {
  return DESIGN_WORDS[state as ProjectDesign["state"]] ?? "In progress";
}

const VERSION_WORDS: Record<ProjectVersion["state"], string> = {
  building: "Building",
  built: "Built",
  build_failed: "Build failed",
  approved: "Approved for printing",
};

export function versionStateText(state: string): string {
  return VERSION_WORDS[state as ProjectVersion["state"]] ?? "In progress";
}

/** Who approved a version: `By you at this PC`, `On a phone`. */
export function approvedByText(by: string): string {
  if (by === "tray") return "By you at this PC";
  if (by.startsWith("phone:")) return "On a phone";
  return "By you";
}

/** Who wrote a version: the person, an agent or Refab. */
export function madeByText(kind: string): string {
  if (kind === "person") return "You";
  if (kind === "agent") return "An agent";
  return "Refab";
}

/** A note's line: `Pixel 8 · 2 h ago`, `Refab Assistant · 1 d ago · Imported`. */
export function noteLine(note: ProjectNote, nowS: number): string {
  return [note.author.name || (note.author.kind === "agent" ? "An agent" : "You"), agoOf(note.created_at, nowS), note.imported ? "Imported" : undefined]
    .filter(Boolean)
    .join(" · ");
}

/** Newest note first. */
export function notesNewestFirst(notes: readonly ProjectNote[]): ProjectNote[] {
  return [...notes].sort((a, b) => (secondsOf(b.created_at) ?? 0) - (secondsOf(a.created_at) ?? 0));
}

/** `2 designs, 14 files (3.2 MB) and 3 notes`, naming only what is there. */
export function whatGoes(project: Pick<Project, "designs" | "files" | "notes" | "bytes_total">): string {
  const parts = [
    count(project.designs.length, "design", "designs"),
    project.files.length > 0 ? `${count(project.files.length, "file", "files")} (${sizeLabel(project.bytes_total)})` : undefined,
    count(project.notes.length, "note", "notes"),
  ].filter((p): p is string => !!p);
  if (parts.length === 0) return "";
  if (parts.length === 1) return parts[0]!;
  return `${parts.slice(0, -1).join(", ")} and ${parts.at(-1)}`;
}

/** The delete question's body, naming what goes and what stays. */
export function deleteQuestion(project: Pick<Project, "designs" | "files" | "notes" | "bytes_total" | "jobs">): string {
  const goes = whatGoes(project);
  const first = goes ? `This deletes its ${goes}, and its folder on this PC.` : "This deletes the project and its folder on this PC.";
  const stays = project.jobs.length > 0 ? " Its print history stays in Activity." : "";
  return `${first}${stays} This cannot be undone.`;
}

/** The note editor's line (projects.md, "Notes"). */
export const NOTE_HINT = "Notes are facts about the project. Never put a password or an access code here.";
