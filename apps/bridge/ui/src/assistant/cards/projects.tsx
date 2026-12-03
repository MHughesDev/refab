// The project cards and the scan tier card (app-socket.md, "Cards";
// projects.md, "HTTP API"; photos-to-cad.md, "A pinned lower tier"), in the
// window. Like every human-only card they carry IDs only: each view reads
// what it shows by that ID, and each change is a person's route called from
// a click in this window with its press (press.ts, checked again in Rust).
// A name or a note's text is typed here, never taken from the Assistant.
//
// The window keeps ProjectCard compact: the summary, the notes with Edit and
// Delete, and Rename, Archive and Delete. Export is on the Projects page on
// this PC. A project that needs attention (projects.md, "Needs attention";
// G-06) shows its name, the mark, what to do and `Try again` (a read).
// ComputeTierCard shows the firewall's line for phones, read-only.

import { useEffect, useState, type FormEvent } from "react";
import {
  NEEDS_ATTENTION_MARK,
  NOTE_MAX_CHARS,
  PROJECT_NAME_MAX_CHARS,
  attentionOf,
  firewallWords,
  needsAttentionWords,
  pinChoices,
  type AttentionRefusal,
  type ComputeStatus,
  type ComputeTier,
  type PinnedTier,
  type Project,
} from "@refab/client";
import { useServer } from "../../context";
import { onPress } from "../../press";
import { Result } from "../../ui";
import { useAct } from "./human";
import { CardFrame, Loading, idOf, useLoad, type CardProps } from "./kit";

// ---------------------------------------------------------------------------
// Words

const PROJECT_ERRORS: Record<string, string> = {
  project_in_use: "This project is still in use: one of its designs is being worked on or one of its prints has not finished. Try again when it is done.",
  not_found: "This project is no longer on your PC.",
  too_large: "This file is larger than 4 GB, too large to import.",
};

/** A project change that failed, in the window's words; anything else as the server said it. */
async function inWords<T>(call: Promise<T>): Promise<T> {
  try {
    return await call;
  } catch (e) {
    const code = e && typeof e === "object" && "code" in e ? (e as { code: unknown }).code : undefined;
    if (code === "bad_project") {
      const why = e instanceof Error && e.message ? ` ${e.message.replace(/\.?$/, ".")}` : "";
      throw new Error(`That file is not a project this PC can import.${why} Nothing was imported.`);
    }
    if (typeof code === "string" && PROJECT_ERRORS[code]) throw new Error(PROJECT_ERRORS[code]);
    throw e;
  }
}

/** `2.4 MB`. */
export function sizeWords(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const units = ["KB", "MB", "GB"];
  let v = bytes / 1024;
  let u = 0;
  while (v >= 1024 && u < units.length - 1) {
    v /= 1024;
    u += 1;
  }
  return `${v >= 10 ? Math.round(v) : Math.round(v * 10) / 10} ${units[u]}`;
}

function count(n: number, one: string, many: string): string | undefined {
  return n > 0 ? `${n} ${n === 1 ? one : many}` : undefined;
}

/** The delete question: the project by name and what goes with it (app-socket.md, "Cards"). */
export function deleteQuestion(project: Pick<Project, "name" | "designs" | "files" | "notes" | "jobs">): string {
  const parts = [count(project.designs.length, "design", "designs"), count(project.files.length, "file", "files"), count(project.notes.length, "note", "notes")].filter(
    (x): x is string => !!x,
  );
  const holds = parts.length <= 1 ? (parts[0] ?? "") : `${parts.slice(0, -1).join(", ")} and ${parts.at(-1)}`;
  const what = holds ? `its ${holds}, and its folder on your PC` : "its folder on your PC";
  const jobs = project.jobs.length > 0 ? " Finished print jobs keep their history." : "";
  return `Delete “${project.name}”? This deletes ${what}.${jobs} This cannot be undone.`;
}

// ---------------------------------------------------------------------------
// ProjectCard

type Mode = { kind: "idle" } | { kind: "rename" } | { kind: "delete" } | { kind: "deleted" } | { kind: "note-edit"; noteId: string } | { kind: "note-delete"; noteId: string };

/** A project read: the project, or what its refusal says when it needs attention. */
type ProjectRead = { project: Project; attention?: undefined } | { project?: undefined; attention: AttentionRefusal };

export function ProjectCardView({ node }: CardProps) {
  const server = useServer();
  const id = idOf(node, "projectId");
  const { data: read, error, reload } = useLoad<ProjectRead>(
    () =>
      server.getProject(id).then(
        (project) => ({ project }),
        (e: unknown) => {
          const attention = attentionOf(e);
          return attention ? { attention } : inWords(Promise.reject(e));
        },
      ),
    id,
  );
  const { busy, result, run } = useAct(reload);
  const [mode, setMode] = useState<Mode>({ kind: "idle" });
  const [text, setText] = useState("");
  if (mode.kind === "deleted") {
    return (
      <CardFrame label="Project deleted">
        <p>Deleted. This project is no longer on your PC.</p>
      </CardFrame>
    );
  }
  if (read?.attention) {
    return (
      <CardFrame label="A project that needs attention" title={read.attention.name ?? "A project"}>
        <p className="error">{NEEDS_ATTENTION_MARK}</p>
        <p>{needsAttentionWords(read.attention.problem)}</p>
        <div className="card-actions">
          <button type="button" className="outlined" onClick={reload}>
            Try again
          </button>
        </div>
      </CardFrame>
    );
  }
  if (!read?.project) {
    return (
      <CardFrame label="A project">
        <Loading error={error} />
      </CardFrame>
    );
  }
  const project = read.project;
  const archived = project.status === "archived";
  const facts = [archived ? "Archived" : undefined, count(project.designs.length, "design", "designs"), count(project.jobs.length, "print job", "print jobs"), sizeWords(project.bytes_total)]
    .filter(Boolean)
    .join(" · ");
  const notes = [...project.notes].sort((a, b) => Date.parse(b.created_at) - Date.parse(a.created_at));
  const typed = text.trim();
  const close = () => setMode({ kind: "idle" });

  const rename = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    if (!typed || typed === project.name) return;
    close();
    run(() => inWords(server.renameProject(id, typed)), "Renamed.");
  };
  const saveNote = (noteId: string) => (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    if (!typed) return;
    close();
    run(() => inWords(server.editProjectNote(id, noteId, typed)), "Saved.");
  };

  return (
    <CardFrame label={`Project ${project.name}`} title={project.name}>
      <p className="muted small">{facts}</p>
      {project.designs.length > 0 && (
        <ul className="plain small">
          {project.designs.map((d) => (
            <li key={d.design_id}>
              {d.name} · {d.versions.length === 1 ? "1 version" : `${d.versions.length} versions`}
            </li>
          ))}
        </ul>
      )}

      <h4>Notes</h4>
      {notes.length === 0 ? (
        <p className="muted small">No notes yet.</p>
      ) : (
        <ul className="plain">
          {notes.map((n) => (
            <li key={n.note_id}>
              {mode.kind === "note-edit" && mode.noteId === n.note_id ? (
                <form onSubmit={onPress(saveNote(n.note_id))}>
                  <textarea aria-label="The note" value={text} maxLength={NOTE_MAX_CHARS} onChange={(e) => setText(e.target.value)} />
                  <p className="muted small">Notes are for facts about the project, never passwords or codes.</p>
                  <div className="card-actions">
                    <button type="submit" className="primary" disabled={busy || !typed || typed === n.text}>
                      Save note
                    </button>
                    <button type="button" className="outlined" onClick={close}>
                      Cancel
                    </button>
                  </div>
                </form>
              ) : (
                <span>{n.text}</span>
              )}
              <span className="muted small"> · {n.author.name || (n.author.kind === "agent" ? "An agent" : "You")}</span>
              {mode.kind === "note-delete" && mode.noteId === n.note_id ? (
                <div className="confirm" role="group" aria-label="Delete this note?">
                  <span>Delete this note? This cannot be undone.</span>
                  <button type="button" className="outlined" onClick={close}>
                    Keep it
                  </button>
                  <button
                    type="button"
                    className="danger"
                    disabled={busy}
                    onClick={onPress(() => {
                      close();
                      run(() => inWords(server.deleteProjectNote(id, n.note_id)), "Note deleted.");
                    })}
                  >
                    Delete note
                  </button>
                </div>
              ) : mode.kind === "idle" ? (
                <div className="card-actions">
                  <button
                    type="button"
                    className="outlined"
                    disabled={busy}
                    onClick={() => {
                      setText(n.text);
                      setMode({ kind: "note-edit", noteId: n.note_id });
                    }}
                  >
                    Edit note
                  </button>
                  <button type="button" className="outlined" disabled={busy} onClick={() => setMode({ kind: "note-delete", noteId: n.note_id })}>
                    Delete note
                  </button>
                </div>
              ) : null}
            </li>
          ))}
        </ul>
      )}

      {mode.kind === "rename" ? (
        <form onSubmit={onPress(rename)}>
          <label>
            New name
            <input aria-label="The project’s new name" value={text} maxLength={PROJECT_NAME_MAX_CHARS} onChange={(e) => setText(e.target.value)} />
          </label>
          <div className="card-actions">
            <button type="submit" className="primary" disabled={busy || !typed || typed === project.name}>
              Save name
            </button>
            <button type="button" className="outlined" onClick={close}>
              Cancel
            </button>
          </div>
        </form>
      ) : mode.kind === "delete" ? (
        <div className="confirm" role="group" aria-label={`Delete ${project.name}?`}>
          <span>{deleteQuestion(project)}</span>
          <button type="button" className="outlined" onClick={close}>
            Keep it
          </button>
          <button
            type="button"
            className="danger"
            disabled={busy}
            onClick={onPress(() => {
              close();
              run(async () => {
                await inWords(server.deleteProject(id));
                setMode({ kind: "deleted" });
              }, "Deleted.");
            })}
          >
            Delete for good
          </button>
        </div>
      ) : mode.kind === "idle" ? (
        <div className="card-actions">
          <button
            type="button"
            className="outlined"
            disabled={busy}
            onClick={() => {
              setText(project.name);
              setMode({ kind: "rename" });
            }}
          >
            Rename
          </button>
          <button
            type="button"
            className="outlined"
            disabled={busy}
            onClick={onPress(() => run(() => inWords(server.setProjectArchived(id, !archived)), archived ? "Back with your projects." : "Archived."))}
          >
            {archived ? "Unarchive" : "Archive"}
          </button>
          <button type="button" className="outlined danger" disabled={busy} onClick={() => setMode({ kind: "delete" })}>
            Delete
          </button>
        </div>
      ) : null}
      <p className="muted small">Export this project from Projects on this PC.</p>
      <Result result={result} />
    </CardFrame>
  );
}

// ---------------------------------------------------------------------------
// ProjectImportCard

export function ProjectImportCardView({ node }: CardProps) {
  const server = useServer();
  const id = idOf(node, "fileId");
  const { data, error } = useLoad(() => server.getFile(id), id);
  const { busy, result, run } = useAct();
  const [imported, setImported] = useState<string | null>(null);
  if (!data) {
    return (
      <CardFrame label="Import a project">
        <Loading error={error} />
      </CardFrame>
    );
  }
  return (
    <CardFrame label={`Import ${data.name}`} title="Import a project">
      <p>
        {data.name} <span className="muted">· {sizeWords(data.size_bytes)}</span>
      </p>
      {imported ? (
        <p role="status">Imported as “{imported}”. It is in Projects; nothing in it is approved for printing until you approve it.</p>
      ) : (
        <div className="card-actions">
          <button
            type="button"
            className="primary"
            disabled={busy}
            onClick={onPress(() =>
              run(async () => {
                const project = await inWords(server.importProject(id));
                setImported(project.name);
              }, "Imported."),
            )}
          >
            Import
          </button>
        </div>
      )}
      <Result result={result} />
    </CardFrame>
  );
}

// ---------------------------------------------------------------------------
// ComputeTierCard

/** How often the scan tier card reads the PC again while it detects. */
const COMPUTE_POLL_MS = 3000;

const TIER_WORDS: Record<ComputeTier, string> = {
  cuda: "NVIDIA graphics: full-quality scans",
  other_gpu: "Other graphics: scans run on the processor for now, coarser",
  cpu: "Processor only: coarser scans",
};

const PIN_WORDS: Record<"none" | "other_gpu" | "cpu", string> = {
  none: "No limit",
  other_gpu: "Other graphics",
  cpu: "Processor only",
};

export function ComputeTierCardView(_props: CardProps) {
  const server = useServer();
  const { data, error, reload } = useLoad<ComputeStatus>(() => server.getCompute(), "compute");
  const { busy, result, run } = useAct(reload);
  // While the PC checks its graphics, read again every 3 s (a read).
  const detecting = data?.detecting === true;
  useEffect(() => {
    if (!detecting) return undefined;
    const timer = setTimeout(reload, COMPUTE_POLL_MS);
    return () => clearTimeout(timer);
  }, [detecting, data]);
  if (!data) {
    return (
      <CardFrame label="Scans on this PC">
        <Loading error={error} />
      </CardFrame>
    );
  }
  const gpu = data.gpu;
  const vram = gpu?.vram_mb ? ` · ${Math.round((gpu.vram_mb / 1024) * 10) / 10} GB` : "";
  const pin = (tier: PinnedTier) => run(() => server.setComputePin(tier), "Saved.");
  return (
    <CardFrame label="Scans on this PC" title="Scans on this PC">
      {data.detecting && <p className="muted">Checking this PC’s graphics…</p>}
      <p>{TIER_WORDS[data.effective_tier]}</p>
      {data.effective_tier !== data.detected_tier && (
        <p className="muted small">Limited by your choice below. This PC could do: {TIER_WORDS[data.detected_tier].toLowerCase()}.</p>
      )}
      <p className="muted small">{gpu ? `${gpu.name}${vram}` : "No graphics card found"}</p>
      {firewallWords(data.firewall) && (
        <p className="muted small" data-testid="compute-firewall">
          {firewallWords(data.firewall)}
        </p>
      )}
      <p className="muted small">
        {data.engine_pack.installed
          ? `Scan engine${data.engine_pack.version ? ` ${data.engine_pack.version}` : ""}`
          : "The scan engine is not added: add it from Settings on this PC."}
      </p>
      <div className="card-actions" role="radiogroup" aria-label="Most this PC may use for scans">
        {pinChoices(data).map((tier) => {
          const key = tier ?? "none";
          const on = data.pinned_tier === tier;
          return (
            <button
              key={key}
              type="button"
              role="radio"
              aria-checked={on}
              className={on ? "primary" : "outlined"}
              disabled={busy}
              onClick={onPress(() => {
                if (!on) pin(tier);
              })}
            >
              {PIN_WORDS[key]}
            </button>
          );
        })}
      </div>
      <div className="card-actions">
        <button type="button" className="outlined" disabled={busy || data.detecting} onClick={onPress(() => run(() => server.detectCompute(), "Checking again."))}>
          Detect again
        </button>
      </div>
      <Result result={result} />
    </CardFrame>
  );
}
