// Projects (desktop-app.md, "Projects"; projects.md): the grid of saved
// projects with their thumbnails, the `Archived` filter and the primary
// `Import…`. A card opens the project's page. Importing is the app's own
// `import_project` command: Rust opens the open dialog and sends the file;
// the server checks it, and a refusal shows in the server's own words.
// A project that needs attention (projects.md, "Needs attention"; G-06)
// carries a plain `Needs attention` mark and what to do.

import { useEffect, useMemo, useState } from "react";
import { NEEDS_ATTENTION_MARK, needsAttentionWords, type ProjectSummary } from "@refab/client";
import { errorMessage, errorOfAnswer, type WindowAnswer } from "../api";
import { useApi } from "../context";
import { onPress } from "../press";
import { Icon, PageHeader, Result } from "../ui";
import { projectsApi } from "./model";
import { FileImage } from "./Viewer";
import { agoOf, projectLine } from "./words";
import "./projects.css";

type Outcome = { ok: boolean; text: string } | null;

/** What to tell the person about an import the server refused. */
export function importRefusal(answer: WindowAnswer): string {
  const e = errorOfAnswer(answer);
  if (answer.status === 413) return "This file is too large to import (over 4 GiB).";
  if (e.code === "bad_project") return `This file cannot be imported: ${e.message}`;
  return e.message;
}

/** The new project's ID from an import's answer, if it was taken. */
export function importedId(answer: WindowAnswer): string | null {
  if (answer.status < 200 || answer.status >= 300) return null;
  try {
    const parsed = JSON.parse(answer.body) as { project?: { project_id?: unknown } };
    return typeof parsed.project?.project_id === "string" ? parsed.project.project_id : null;
  } catch {
    return null;
  }
}

export function ProjectsPage({ onOpen }: { onOpen: (projectId: string) => void }) {
  const tray = useApi();
  const server = useMemo(() => projectsApi(tray), [tray]);
  const [archived, setArchived] = useState(false);
  const [list, setList] = useState<ProjectSummary[] | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [result, setResult] = useState<Outcome>(null);
  const [importing, setImporting] = useState(false);

  useEffect(() => {
    let gone = false;
    setList(null);
    setLoadError(null);
    server.listProjects({ status: archived ? "archived" : "active", limit: 200 }).then(
      (l) => !gone && setList(l),
      (e: unknown) => !gone && setLoadError(errorMessage(e)),
    );
    return () => {
      gone = true;
    };
  }, [server, archived]);

  // The open dialog and the upload start in the click's own handler, with its press.
  const startImport = onPress(() => {
    setResult(null);
    setImporting(true);
    tray
      .importProject()
      .then(
        (answer) => {
          if (!answer) return;
          const id = importedId(answer);
          if (id) onOpen(id);
          else setResult({ ok: false, text: importRefusal(answer) });
        },
        (e: unknown) => setResult({ ok: false, text: errorMessage(e) }),
      )
      .finally(() => setImporting(false));
  });

  const nowS = Math.floor(Date.now() / 1000);
  return (
    <>
      <PageHeader
        title="Projects"
        actions={
          <button type="button" className="primary" onClick={startImport} disabled={importing}>
            <Icon name="plus" /> {importing ? "Importing…" : "Import…"}
          </button>
        }
      />
      <div className="project-filter" role="group" aria-label="Show">
        <button type="button" className={archived ? "outlined" : "outlined on"} aria-pressed={!archived} onClick={() => setArchived(false)}>
          Projects
        </button>
        <button type="button" className={archived ? "outlined on" : "outlined"} aria-pressed={archived} onClick={() => setArchived(true)}>
          Archived
        </button>
        <Result result={result} />
      </div>
      {loadError && <p className="error" role="alert">{loadError}</p>}
      {!list && !loadError && <p className="muted">Loading…</p>}
      {list && list.length === 0 && (
        <div className="card empty">
          <p>
            {archived
              ? "No archived projects."
              : "No projects yet. Ask the Assistant to design a part, or import a .refab file from another PC."}
          </p>
        </div>
      )}
      {list && list.length > 0 && (
        <ul className="project-grid" aria-label={archived ? "Archived projects" : "Projects"}>
          {list.map((p) => (
            <li key={p.project_id}>
              <button type="button" className="project-card" onClick={() => onOpen(p.project_id)}>
                {p.thumbnail_file_id ? (
                  <FileImage file={{ file_id: p.thumbnail_file_id, media_type: "image/png" }} alt={`${p.name}, picture`} tray={tray} />
                ) : (
                  <span className="thumb thumb-empty" aria-hidden="true">
                    <Icon name="folder" size={32} />
                  </span>
                )}
                <strong>{p.name}</strong>
                {p.needs_attention && (
                  <>
                    <span className="error small">{NEEDS_ATTENTION_MARK}</span>
                    <span className="muted small">{needsAttentionWords(p.needs_attention.problem)}</span>
                  </>
                )}
                <span className="muted small">{projectLine(p)}</span>
                <span className="muted small">Changed {agoOf(p.updated_at, nowS) ?? "—"}</span>
              </button>
            </li>
          ))}
        </ul>
      )}
    </>
  );
}
