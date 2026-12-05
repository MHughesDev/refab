// Settings › Slicer (G-01; desktop-app.md; jobs-api.md, "Slicer"): the
// slicer Refab found on this PC, how, and the two presses. `Find again` is
// `POST /v1/slicer/find` through `api`. `Choose…` is the tray's own
// `choose_slicer`: Rust opens the open dialog and sends the picked program
// to `PUT /v1/slicer`; the window never names a path. The words are the
// phone's (packages/client `slicerLines`).

import { useEffect, useState } from "react";
import { slicerLines, slicerName, type SlicerStatus } from "@refab/client";
import { errorMessage, errorOfAnswer } from "../api";
import { useApi, useServer } from "../context";
import { onPress } from "../press";
import { Result } from "../ui";

/** What `Find again` or `Choose…` ended with, in one line. */
function outcomeOf(status: SlicerStatus): { ok: boolean; text: string } {
  const lines = slicerLines(status);
  return status.found ? { ok: true, text: `Refab will use ${slicerName(status.found)}.` } : { ok: false, text: lines.title };
}

export function SlicerSettings() {
  const tray = useApi();
  const server = useServer();
  const [status, setStatus] = useState<SlicerStatus | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);

  useEffect(() => {
    let gone = false;
    server.getSlicer().then(
      (s) => !gone && setStatus(s),
      (e: unknown) => !gone && setLoadError(errorMessage(e)),
    );
    return () => {
      gone = true;
    };
  }, [server]);

  const run = (call: () => Promise<SlicerStatus | null>) => {
    setBusy(true);
    setResult(null);
    call()
      .then(
        (s) => {
          if (!s) return;
          setStatus(s);
          setLoadError(null);
          setResult(outcomeOf(s));
        },
        (e: unknown) => setResult({ ok: false, text: errorMessage(e) }),
      )
      .finally(() => setBusy(false));
  };

  const findAgain = () => run(() => server.findSlicer());
  const choose = () =>
    run(async () => {
      const answer = await tray.chooseSlicer();
      if (!answer) return null;
      if (answer.status < 200 || answer.status >= 300) throw errorOfAnswer(answer);
      return (JSON.parse(answer.body) as { slicer: SlicerStatus }).slicer;
    });

  const lines = status ? slicerLines(status) : null;
  return (
    <div className="stack" aria-label="Slicer">
      <p className="muted">
        Refab finds OrcaSlicer or PrusaSlicer on this PC by itself, at every start and before each slice, and uses it through its command line. Refab
        never downloads a slicer.
      </p>
      {lines && (
        <div className="stack" aria-label="Slicer found">
          <strong>{lines.title}</strong>
          {lines.detail && <span>{lines.detail}</span>}
          {lines.path && <span className="muted small">{lines.path}</span>}
        </div>
      )}
      {!lines && loadError && <p className="error">{loadError}</p>}
      {!lines && !loadError && <p className="muted">Looking…</p>}
      <div className="row">
        <button type="button" className="outlined" disabled={busy} onClick={onPress(findAgain)}>
          Find again
        </button>
        <button type="button" className="outlined" disabled={busy} onClick={onPress(choose)}>
          Choose…
        </button>
      </div>
      <Result result={result} />
    </div>
  );
}
