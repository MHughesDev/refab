// Settings › Scanning's scan engine (P1-26; desktop-app.md; ADR-0043). The
// window shows what Rust reports and passes the person's presses on: Rust
// downloads the pack from this version's release, checks it against the
// size and SHA-256 built into the app, asks the server to hold it (never
// while a scan runs) and moves it into place.
//
// W-11 (ADR-0060 item 3): there is no `Add` button. The engine downloads by
// itself the first time a scan or a design from photos needs it (Rust does
// the same checked add then); this shows its progress. `Update the scan
// engine` and `Remove the scan engine` stay presses.

import { useEffect, useState } from "react";
import { errorMessage, type EngineStatus } from "../api";
import { useApi } from "../context";
import { onPress } from "../press";
import { Result } from "../ui";

/** How often the window reads the progress while an action runs. */
export const ENGINE_POLL_MS = 1000;

/** How often it looks for an add started by a need while none is installed. */
export const ENGINE_WAIT_MS = 10_000;

/** Settings › Scanning's line before the first need (W-11). */
export function firstNeedWords(size: string | null): string {
  return `Downloads by itself the first time you scan${size ? ` (${size})` : ""}.`;
}

/** `1.4 GB`, `312 MB` (as Windows counts them, in 1024s). */
export function sizeWords(bytes: number): string {
  const mb = bytes / (1024 * 1024);
  if (mb >= 1024) return `${(Math.round((mb / 1024) * 10) / 10).toFixed(1)} GB`;
  return `${bytes === 0 ? 0 : Math.max(1, Math.round(mb))} MB`;
}

function stepWords(s: NonNullable<EngineStatus["working"]>): string {
  if (s.action === "add") {
    return s.step === "downloading" && s.total > 0
      ? `Adding the scan engine… ${sizeWords(s.done)} of ${sizeWords(s.total)}`
      : "Adding the scan engine…";
  }
  if (s.step === "downloading") return `Downloading… ${sizeWords(s.done)} of ${sizeWords(s.total)}`;
  if (s.step === "checking") return "Checking…";
  return s.action === "remove" ? "Removing…" : s.action === "update" ? "Updating…" : "Adding…";
}

export function ScanEngine() {
  const api = useApi();
  const [status, setStatus] = useState<EngineStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [asking, setAsking] = useState(false);
  const working = status?.working != null;

  useEffect(() => {
    let live = true;
    api.scanEngine().then(
      (s) => live && setStatus(s),
      (e: unknown) => live && setError(errorMessage(e)),
    );
    return () => {
      live = false;
    };
  }, [api]);

  // While an action runs, read its progress every second (a read); while
  // none is installed, look now and then for an add a need started.
  const waiting = status !== null && !status.installed && status.offered;
  useEffect(() => {
    if (!working && !waiting) return undefined;
    const timer = setTimeout(
      () => {
        api.scanEngine().then(setStatus, () => {});
      },
      working ? ENGINE_POLL_MS : ENGINE_WAIT_MS,
    );
    return () => clearTimeout(timer);
  }, [api, working, waiting, status]);

  const act = async (call: () => Promise<EngineStatus>) => {
    setError(null);
    setAsking(false);
    try {
      setStatus(await call());
    } catch (e) {
      setError(errorMessage(e));
    }
  };

  if (!status) {
    return <p className="muted">{error ?? "Reading the scan engine…"}</p>;
  }
  const size = status.size != null ? sizeWords(status.size) : null;
  return (
    <div className="scan-engine" aria-label="Scan engine">
      <h3>Scan engine</h3>
      {status.working ? (
        <div role="status">
          <p>{stepWords(status.working)}</p>
          {status.working.step === "downloading" && status.working.total > 0 && (
            <progress max={status.working.total} value={status.working.done} aria-label="Download" />
          )}
        </div>
      ) : status.installed ? (
        <>
          <p>Scan engine {status.installed.version}</p>
          <div className="card-actions">
            {status.update_offered && (
              <button type="button" className="primary" onClick={onPress(() => void act(api.updateScanEngine))}>
                Update the scan engine
              </button>
            )}
            {status.update_offered && size && <span className="muted small">{size} download</span>}
            {!asking && (
              <button type="button" className="outlined" onClick={() => setAsking(true)}>
                Remove the scan engine
              </button>
            )}
          </div>
          {asking && (
            <div className="confirm" role="alertdialog" aria-label="Remove the scan engine?">
              <p>
                <strong>Remove the scan engine?</strong> Scans stay off until it is added again.
              </p>
              <div className="card-actions">
                <button type="button" className="danger" onClick={onPress(() => void act(api.removeScanEngine))}>
                  Remove
                </button>
                <button type="button" className="outlined" onClick={() => setAsking(false)}>
                  Keep it
                </button>
              </div>
            </div>
          )}
        </>
      ) : status.offered ? (
        <>
          <p>{firstNeedWords(size)}</p>
          <p className="muted small">
            It comes from this version's release on GitHub, is checked against the size and SHA-256 built into Refab, and needs no administrator.
          </p>
        </>
      ) : (
        <p className="muted">This build of Refab does not offer the scan engine. Each release on GitHub has it.</p>
      )}
      {!status.working && status.last && <Result result={{ ok: status.last.ok, text: status.last.message }} />}
      {error && <Result result={{ ok: false, text: error }} />}
    </div>
  );
}
