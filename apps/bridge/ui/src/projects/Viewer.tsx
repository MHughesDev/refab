// The project page's 3D view (desktop-app.md, "As built (P1-16): Projects"):
// it opens on the latest design version's part, and the person picks any
// other STL or 3MF of the project. The bytes come from the app's
// `project_file` command; three.js draws them with WebGL. Without WebGL,
// one line says so and the rest of the page works.

import { useEffect, useRef, useState } from "react";
import type { Project, ProjectFile } from "@refab/client";
import type { TrayApi } from "../api";
import { errorCode, errorMessage } from "../api";
import { defaultViewable, modelKind, viewables } from "./model";
import { fileName, sizeLabel } from "./words";

type Shown = { kind: "loading" } | { kind: "ready" } | { kind: "no_gl" } | { kind: "error"; text: string };

export function Viewer({ project, tray }: { project: Project; tray: Pick<TrayApi, "projectFile"> }) {
  const files = viewables(project);
  const first = defaultViewable(project);
  const [chosen, setChosen] = useState<string | undefined>(first?.file_id);
  const file: ProjectFile | undefined = files.find((f) => f.file_id === chosen) ?? first;
  const canvas = useRef<HTMLCanvasElement>(null);
  const [shown, setShown] = useState<Shown>({ kind: "loading" });

  useEffect(() => {
    if (!file || !canvas.current) return;
    const kind = modelKind(file);
    if (!kind) return;
    let gone = false;
    let view: { dispose(): void } | null = null;
    setShown({ kind: "loading" });
    Promise.all([tray.projectFile(file.file_id), import("./scene")])
      .then(([bytes, scene]) => {
        if (gone || !canvas.current) return;
        let model;
        try {
          model = scene.parseModel(bytes, kind);
        } catch {
          setShown({ kind: "error", text: "This model could not be read." });
          return;
        }
        try {
          view = scene.drawModel(canvas.current, model, document.documentElement.dataset.theme === "dark");
          setShown({ kind: "ready" });
        } catch {
          setShown({ kind: "no_gl" });
        }
      })
      .catch((e: unknown) => {
        if (gone) return;
        setShown({ kind: "error", text: errorCode(e) === "too_large" ? "This model is too large to show here." : errorMessage(e) });
      });
    return () => {
      gone = true;
      view?.dispose();
    };
  }, [file?.file_id, tray]);

  if (!file) {
    return <p className="muted">No model to show yet. A design's parts and uploaded STL or 3MF files show here.</p>;
  }
  return (
    <div className="viewer">
      <div className="viewer-stage">
        <canvas ref={canvas} className="viewer-canvas" aria-label={`3D view of ${fileName(file, project)}`} />
        {shown.kind !== "ready" && (
          <p className="viewer-note muted" role={shown.kind === "error" ? "alert" : "status"}>
            {shown.kind === "loading" && "Loading the model…"}
            {shown.kind === "no_gl" && "The 3D view cannot show on this PC (no WebGL). The files are below."}
            {shown.kind === "error" && shown.text}
          </p>
        )}
      </div>
      <div className="viewer-side">
        <p className="muted small">Drag to turn, right-drag to move, scroll to zoom.</p>
        {files.length > 1 && (
          <ul className="viewer-list" aria-label="Models">
            {files.map((f) => (
              <li key={f.file_id}>
                <button
                  type="button"
                  className={f.file_id === file.file_id ? "viewer-pick on" : "viewer-pick"}
                  aria-pressed={f.file_id === file.file_id}
                  onClick={() => setChosen(f.file_id)}
                >
                  <span>{fileName(f, project)}</span>
                  <span className="muted small">{sizeLabel(f.bytes)}</span>
                </button>
              </li>
            ))}
          </ul>
        )}
      </div>
    </div>
  );
}

/** A photo or render from the project, as a `data:` image (the CSP's `img-src`). */
export function FileImage({ file, alt, tray }: { file: Pick<ProjectFile, "file_id" | "media_type">; alt: string; tray: Pick<TrayApi, "projectFile"> }) {
  const [src, setSrc] = useState<string | null>(null);
  useEffect(() => {
    let gone = false;
    tray.projectFile(file.file_id).then(
      (bytes) => !gone && setSrc(dataUrl(bytes, file.media_type)),
      () => {},
    );
    return () => {
      gone = true;
    };
  }, [file.file_id, file.media_type, tray]);
  return src ? <img src={src} alt={alt} className="thumb" /> : <span className="thumb thumb-empty" role="img" aria-label={alt} />;
}

/** Bytes as a `data:` URL; only image types are used. */
export function dataUrl(bytes: ArrayBuffer, mediaType: string): string {
  const type = /^image\/(png|jpeg|webp|gif)$/.test(mediaType) ? mediaType : "application/octet-stream";
  const view = new Uint8Array(bytes);
  let text = "";
  for (let i = 0; i < view.length; i += 0x8000) {
    text += String.fromCharCode(...view.subarray(i, i + 0x8000));
  }
  return `data:${type};base64,${btoa(text)}`;
}
