// A project's page (desktop-app.md, "Projects" and "As built (P1-16)"):
// the 3D view, photos, designs and their versions with the human-only
// `Approve for printing`, files by role with `Show in folder`, notes and
// prints; `Rename`, `Archive`, `Export…` and `Delete`. Every change is the
// person's own click with its press: nothing here acts on its own, and
// nothing here starts a print. A project that needs attention (projects.md,
// "Needs attention"; G-06) shows its name, the mark, what to do and
// `Try again`, which reads it again; nothing else.

import { useCallback, useEffect, useMemo, useState, type FormEvent } from "react";
import { NEEDS_ATTENTION_MARK, NOTE_MAX_CHARS, RefabApiError, attentionOf, needsAttentionWords, stateText } from "@refab/client";
import type { AttentionRefusal, Project, ProjectDesign, ProjectNote, ProjectVersion } from "@refab/client";
import { errorMessage, type TrayApi } from "../api";
import { useApi } from "../context";
import { onPress } from "../press";
import { Card, PageHeader, Result } from "../ui";
import { canApprove, latestVersion, projectsApi, type ProjectsApi } from "./model";
import { FileImage, Viewer } from "./Viewer";
import {
  NOTE_HINT,
  agoOf,
  approvedByText,
  deleteQuestion,
  designStateText,
  fileName,
  filesByRole,
  madeByText,
  noteLine,
  notesNewestFirst,
  sizeLabel,
  versionStateText,
} from "./words";
import "./projects.css";

type Outcome = { ok: boolean; text: string } | null;

const APPROVE_REFUSALS: Record<string, string> = {
  version_not_built: "This version is not built yet.",
  version_not_latest: "A newer version exists. Approve that one instead.",
  design_not_in_review: "This design is not waiting for your review.",
};

/** What to say about a failed call: the server's words, or ours for a known refusal. */
function failure(e: unknown, words: Record<string, string> = {}): string {
  if (e instanceof RefabApiError && words[e.code]) return words[e.code]!;
  return errorMessage(e);
}

/** Runs one press's call, reports it in one line, then reloads the project. */
function useAct(reload: () => void) {
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<Outcome>(null);
  const run = (call: () => Promise<unknown>, done: string, words?: Record<string, string>) => {
    setBusy(true);
    setResult(null);
    return call()
      .then(
        () => {
          setResult({ ok: true, text: done });
          return true;
        },
        (e: unknown) => {
          setResult({ ok: false, text: failure(e, words) });
          return false;
        },
      )
      .finally(() => {
        setBusy(false);
        reload();
      });
  };
  return { busy, result, run, setResult };
}

export function ProjectPage({ projectId, onBack, onGone }: { projectId: string; onBack: () => void; onGone: () => void }) {
  const tray = useApi();
  const server = useMemo(() => projectsApi(tray), [tray]);
  const [project, setProject] = useState<Project | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [attention, setAttention] = useState<AttentionRefusal | null>(null);
  const [seq, setSeq] = useState(0);
  const reload = useCallback(() => setSeq((n) => n + 1), []);
  const header = useAct(reload);
  const [renaming, setRenaming] = useState<string | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);

  useEffect(() => {
    let gone = false;
    server.getProject(projectId).then(
      (p) => {
        if (gone) return;
        setProject(p);
        setLoadError(null);
        setAttention(null);
      },
      (e: unknown) => {
        if (gone) return;
        const a = attentionOf(e);
        setAttention(a ?? null);
        if (a) setProject(null);
        setLoadError(a ? null : errorMessage(e));
      },
    );
    return () => {
      gone = true;
    };
  }, [server, projectId, seq]);

  const crumbs = (
    <>
      <button type="button" className="link" onClick={onBack}>
        Projects
      </button>
      {project && <span aria-hidden="true"> › </span>}
      {project && <span>{project.name}</span>}
    </>
  );

  if (attention) {
    return (
      <>
        <PageHeader
          title={attention.name ?? "Project"}
          crumbs={
            <>
              {crumbs}
              {attention.name && <span aria-hidden="true"> › </span>}
              {attention.name && <span>{attention.name}</span>}
            </>
          }
        />
        <Card title={NEEDS_ATTENTION_MARK} label="Needs attention">
          <p data-testid="project-attention">{needsAttentionWords(attention.problem)}</p>
          <button type="button" className="outlined" onClick={reload}>
            Try again
          </button>
        </Card>
      </>
    );
  }

  if (!project) {
    return (
      <>
        <PageHeader title="Project" crumbs={crumbs} />
        {loadError ? <p className="error" role="alert">{loadError}</p> : <p className="muted">Loading…</p>}
      </>
    );
  }

  const archived = project.status === "archived";
  const submitRename = onPress((e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const name = (renaming ?? "").trim();
    if (!name || name === project.name) {
      setRenaming(null);
      return;
    }
    void header.run(() => server.renameProject(project.project_id, name), "Renamed.").then((ok) => ok && setRenaming(null));
  });
  const exportIt = onPress(() => {
    header.setResult(null);
    tray.exportProject(project.project_id, project.name).then(
      (done) => done && header.setResult({ ok: true, text: `Saved ${done.file_name} (${sizeLabel(done.bytes)}).` }),
      (e: unknown) => header.setResult({ ok: false, text: errorMessage(e) }),
    );
  });

  return (
    <>
      <PageHeader
        title={project.name}
        crumbs={crumbs}
        actions={
          <>
            <button type="button" className="outlined" onClick={() => setRenaming(project.name)} disabled={header.busy}>
              Rename
            </button>
            <button
              type="button"
              className="outlined"
              disabled={header.busy}
              onClick={onPress(() =>
                header.run(
                  () => server.setProjectStatus(project.project_id, archived ? "active" : "archived"),
                  archived ? "Restored." : "Archived. It is under Archived on Projects.",
                ),
              )}
            >
              {archived ? "Restore" : "Archive"}
            </button>
            <button type="button" className="outlined danger-text" onClick={() => setConfirmDelete(true)} disabled={header.busy}>
              Delete
            </button>
            <button type="button" className="primary" onClick={exportIt}>
              Export…
            </button>
          </>
        }
      />
      {renaming !== null && (
        <form className="row project-rename" onSubmit={submitRename} aria-label="Rename project">
          <label htmlFor="project-name">Name</label>
          <input id="project-name" value={renaming} maxLength={64} onChange={(e) => setRenaming(e.target.value)} autoFocus />
          <button type="submit" className="primary" disabled={header.busy || renaming.trim().length === 0}>
            Save
          </button>
          <button type="button" className="outlined" onClick={() => setRenaming(null)}>
            Cancel
          </button>
        </form>
      )}
      {confirmDelete && <DeleteQuestion project={project} server={server} onKeep={() => setConfirmDelete(false)} onDeleted={onGone} />}
      <Result result={header.result} />
      {archived && <p className="notice">This project is archived. Restore it to add notes.</p>}
      <div className="two-col">
        <div className="col">
          <Card title="3D view">
            <Viewer project={project} tray={tray} />
          </Card>
          <Designs project={project} server={server} reload={reload} />
          <Notes project={project} server={server} reload={reload} />
        </div>
        <div className="col">
          <Photos project={project} tray={tray} />
          <Files project={project} tray={tray} />
          <Prints project={project} />
        </div>
      </div>
    </>
  );
}

/** `Delete <name>?`, naming what goes; nothing is sent until `Delete project`. */
function DeleteQuestion({ project, server, onKeep, onDeleted }: { project: Project; server: ProjectsApi; onKeep: () => void; onDeleted: () => void }) {
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<Outcome>(null);
  const remove = onPress(() => {
    setBusy(true);
    setResult(null);
    server.deleteProject(project.project_id).then(
      () => onDeleted(),
      (e: unknown) => {
        setBusy(false);
        setResult({ ok: false, text: failure(e) });
      },
    );
  });
  return (
    <section className="band project-delete" role="alertdialog" aria-label={`Delete ${project.name}?`}>
      <div className="stack">
        <strong>Delete {project.name}?</strong>
        <p>{deleteQuestion(project)}</p>
        <div className="row">
          <button type="button" className="outlined" onClick={onKeep} disabled={busy}>
            Keep it
          </button>
          <button type="button" className="danger" onClick={remove} disabled={busy}>
            Delete project
          </button>
        </div>
        <Result result={result} />
      </div>
    </section>
  );
}

function Designs({ project, server, reload }: { project: Project; server: ProjectsApi; reload: () => void }) {
  const act = useAct(reload);
  if (project.designs.length === 0) return null;
  return (
    <Card title="Designs">
      {project.designs.map((d) => (
        <Design key={d.design_id} design={d} server={server} act={act} />
      ))}
      <Result result={act.result} />
    </Card>
  );
}

function Design({ design, server, act }: { design: ProjectDesign; server: ProjectsApi; act: ReturnType<typeof useAct> }) {
  const versions = [...design.versions].sort((a, b) => b.version - a.version);
  const nowS = Math.floor(Date.now() / 1000);
  const latest = latestVersion(design);
  return (
    <section className="project-design" aria-label={design.name}>
      <h3>
        {design.name} <span className="muted small">· {designStateText(design.state)}</span>
      </h3>
      {versions.length === 0 ? (
        <p className="muted small">No version yet.</p>
      ) : (
        <table className="table rows" aria-label={`Versions of ${design.name}`}>
          <thead>
            <tr>
              <th scope="col">Version</th>
              <th scope="col">What changed</th>
              <th scope="col">Status</th>
              <th scope="col">
                <span className="sr-only">Approve</span>
              </th>
            </tr>
          </thead>
          <tbody>
            {versions.map((v: ProjectVersion) => (
              <tr key={v.version_id}>
                <th scope="row">
                  v{v.version}
                  {latest?.version === v.version && <span className="muted small"> · latest</span>}
                </th>
                <td>
                  {v.change_summary || "—"}
                  <div className="muted small">
                    {madeByText(v.created_by.kind)} · {agoOf(v.created_at, nowS) ?? "—"}
                  </div>
                </td>
                <td>
                  {versionStateText(v.state)}
                  {v.approved && (
                    <div className="muted small">
                      {approvedByText(v.approved.by)} · {agoOf(v.approved.at, nowS) ?? "—"}
                    </div>
                  )}
                </td>
                <td>
                  {canApprove(design, v) && (
                    <div className="stack">
                      <button
                        type="button"
                        className="primary"
                        disabled={act.busy}
                        onClick={onPress(() =>
                          act.run(
                            () => server.approveDesignVersion(v.version_id),
                            `${design.name} v${v.version} is approved for printing.`,
                            APPROVE_REFUSALS,
                          ),
                        )}
                      >
                        Approve for printing
                      </button>
                      <span className="muted small">Each print still asks for your OK.</span>
                    </div>
                  )}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </section>
  );
}

function Notes({ project, server, reload }: { project: Project; server: ProjectsApi; reload: () => void }) {
  const act = useAct(reload);
  const [draft, setDraft] = useState("");
  const [editing, setEditing] = useState<{ id: string; text: string } | null>(null);
  const nowS = Math.floor(Date.now() / 1000);
  const archived = project.status === "archived";
  const add = onPress((e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const text = draft.trim();
    if (!text) return;
    void act.run(() => server.addProjectNote(project.project_id, text), "Note added.").then((ok) => ok && setDraft(""));
  });
  const save = onPress((e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    if (!editing) return;
    const text = editing.text.trim();
    if (!text) return;
    void act.run(() => server.editProjectNote(project.project_id, editing.id, text), "Note saved.").then((ok) => ok && setEditing(null));
  });
  return (
    <Card title="Notes">
      {!archived && (
        <form className="stack" onSubmit={add} aria-label="Add a note">
          <label htmlFor="note-new" className="sr-only">
            A new note
          </label>
          <textarea id="note-new" rows={2} maxLength={NOTE_MAX_CHARS} value={draft} onChange={(e) => setDraft(e.target.value)} placeholder="A fact worth remembering" />
          <div className="row">
            <button type="submit" className="outlined" disabled={act.busy || draft.trim().length === 0}>
              Add note
            </button>
            <span className="muted small">{NOTE_HINT}</span>
          </div>
        </form>
      )}
      {project.notes.length === 0 && <p className="muted">No notes yet.</p>}
      <ul className="project-notes" aria-label="Notes">
        {notesNewestFirst(project.notes).map((n: ProjectNote) => (
          <li key={n.note_id}>
            {editing?.id === n.note_id ? (
              <form className="stack" onSubmit={save} aria-label="Edit the note">
                <label htmlFor={`note-${n.note_id}`} className="sr-only">
                  Note
                </label>
                <textarea
                  id={`note-${n.note_id}`}
                  rows={2}
                  maxLength={NOTE_MAX_CHARS}
                  value={editing.text}
                  onChange={(e) => setEditing({ id: n.note_id, text: e.target.value })}
                />
                <div className="row">
                  <button type="submit" className="outlined" disabled={act.busy || editing.text.trim().length === 0}>
                    Save
                  </button>
                  <button type="button" className="link" onClick={() => setEditing(null)}>
                    Cancel
                  </button>
                  <span className="muted small">{NOTE_HINT}</span>
                </div>
              </form>
            ) : (
              <>
                <p>{n.text}</p>
                <div className="row muted small">
                  <span>{noteLine(n, nowS)}</span>
                  <button type="button" className="link" onClick={() => setEditing({ id: n.note_id, text: n.text })}>
                    Edit
                  </button>
                  <button
                    type="button"
                    className="link danger-text"
                    aria-label="Delete note"
                    disabled={act.busy}
                    onClick={onPress(() => act.run(() => server.deleteProjectNote(project.project_id, n.note_id), "Note deleted."))}
                  >
                    Delete
                  </button>
                </div>
              </>
            )}
          </li>
        ))}
      </ul>
      <Result result={act.result} />
    </Card>
  );
}

const PHOTOS_SHOWN = 24;

function Photos({ project, tray }: { project: Project; tray: Pick<TrayApi, "projectFile"> }) {
  const photos = project.files.filter((f) => f.role === "photo").sort((a, b) => a.path.localeCompare(b.path, undefined, { numeric: true }));
  if (photos.length === 0) return null;
  return (
    <Card title="Photos">
      <ul className="photo-grid" aria-label="Photos">
        {photos.slice(0, PHOTOS_SHOWN).map((f) => (
          <li key={f.file_id}>
            <FileImage file={f} alt={fileName(f, project)} tray={tray} />
          </li>
        ))}
      </ul>
      {photos.length > PHOTOS_SHOWN && <p className="muted small">And {photos.length - PHOTOS_SHOWN} more, under Files.</p>}
    </Card>
  );
}

function Files({ project, tray }: { project: Project; tray: Pick<TrayApi, "showInFolder"> }) {
  const [result, setResult] = useState<Outcome>(null);
  const groups = filesByRole(project);
  const nowS = Math.floor(Date.now() / 1000);
  return (
    <Card title="Files">
      {groups.length === 0 && <p className="muted">No files yet.</p>}
      {groups.map((g) => (
        <section key={g.role} className="project-files" aria-label={g.label}>
          <h3>{g.label}</h3>
          <table className="table rows" aria-label={`${g.label} files`}>
            <tbody>
              {g.files.map(({ file, name }) => (
                <tr key={file.file_id}>
                  <th scope="row">{name}</th>
                  <td className="nowrap muted small">{sizeLabel(file.bytes)}</td>
                  <td className="nowrap muted small">{agoOf(file.created_at, nowS) ?? "—"}</td>
                  <td className="right">
                    <button
                      type="button"
                      className="link"
                      aria-label={`Show ${name} in folder`}
                      onClick={onPress(() => {
                        setResult(null);
                        tray.showInFolder(project.project_id, file.file_id).catch((e: unknown) => setResult({ ok: false, text: errorMessage(e) }));
                      })}
                    >
                      Show in folder
                    </button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </section>
      ))}
      <Result result={result} />
    </Card>
  );
}

function Prints({ project }: { project: Project }) {
  const nowS = Math.floor(Date.now() / 1000);
  const jobs = [...project.jobs].sort((a, b) => b.created_at.localeCompare(a.created_at));
  return (
    <Card title="Prints">
      {jobs.length === 0 ? (
        <p className="muted">Nothing printed from this project yet.</p>
      ) : (
        <table className="table rows" aria-label="Prints">
          <thead>
            <tr>
              <th scope="col">Print</th>
              <th scope="col">Printer</th>
              <th scope="col">Status</th>
              <th scope="col">When</th>
            </tr>
          </thead>
          <tbody>
            {jobs.map((j) => (
              <tr key={j.job_id}>
                <th scope="row">{j.name}</th>
                <td>{j.printer_name ?? "A removed printer"}</td>
                <td>{stateText(j.state)}</td>
                <td className="nowrap">{agoOf(j.updated_at, nowS) ?? "—"}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </Card>
  );
}
