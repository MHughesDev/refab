// Updates (releases.md, "Updates"; desktop-app.md, Settings → Updates and
// the PC panel). The window only shows the updater's state and passes
// `Check now` on. From W-11 (ADR-0060 item 1) a signed newer version
// installs by itself (`bridge.auto_update`, on by default) the first time
// every printer is idle, no job is waiting and no approval is pending:
// Rust checks the signature, waits, and stops the server and the bridge
// before the installer runs. There is no `Install`, `Install when idle`,
// `Don't wait` or `Check for updates daily`.

import { useEffect, useState } from "react";
import { errorMessage, type UpdateStatus } from "../api";
import { useApi } from "../context";
import { onPress } from "../press";

/** How often the window reads the updater's state. */
export const UPDATE_POLL_MS = 10_000;

// One state for every reader (the PC panel and Settings → Updates): the
// latest answer, from a poll or from a press.
let latest: UpdateStatus | null = null;
const readers = new Set<(s: UpdateStatus) => void>();

/** Show this answer everywhere. */
export function publishUpdate(status: UpdateStatus): void {
  latest = status;
  readers.forEach((r) => r(status));
}

/** Forget the shared answer (tests). */
export function resetUpdateState(): void {
  latest = null;
}

/** The updater's state, read now and every 10 s; `null` until the first answer. */
export function useUpdate(): UpdateStatus | null {
  const api = useApi();
  const [status, setStatus] = useState<UpdateStatus | null>(latest);
  useEffect(() => {
    let live = true;
    readers.add(setStatus);
    const read = () => {
      api.updateStatus().then(
        (s) => {
          if (live) publishUpdate(s);
        },
        () => {},
      );
    };
    read();
    const timer = setInterval(read, UPDATE_POLL_MS);
    return () => {
      live = false;
      readers.delete(setStatus);
      clearInterval(timer);
    };
  }, [api]);
  return status;
}

/** The PC panel's update line. `version` is the app's, when the status has not come yet. */
export function updateLine(status: UpdateStatus | null, version?: string): string {
  const v = status?.version ?? version;
  const mine = v ? `v${v}` : "";
  if (!status) return mine;
  switch (status.state) {
    case "not_set_up":
    case "not_checked":
      return mine;
    case "checking":
      return `${mine} · Checking for updates`;
    case "up_to_date":
      return `${mine} · Up to date`;
    case "available":
      return status.auto_update === false ? `${mine} · Updates are off` : `Updating to ${status.release.version} when the printers are idle`;
    case "waiting_for_idle":
      return `Updating to ${status.release.version} when the printers are idle`;
    case "downloading":
    case "installing":
      return `Installing ${status.release.version}…`;
    case "could_not_check":
      return "Update could not be checked";
    case "not_installed":
      return "Update not installed";
  }
}

function checkedWord(ms: number | null): string | null {
  if (ms === null) return null;
  const d = new Date(ms);
  return `Last checked ${d.toLocaleDateString()} ${d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}.`;
}

/**
 * Settings › Updates' one status line (W-11): `Refab 0.2.0 · Up to date`,
 * `Updating to 0.3.0 when the printers are idle`, `Installing 0.3.0…`,
 * `Updates are off`, `Updates are not set up in this build.`, or why the
 * last check or install failed. `detail` is the reason it waits, or the
 * failure's words.
 */
export function updateStatusLine(status: UpdateStatus): { line: string; detail?: string } {
  const mine = `Refab ${status.version}`;
  switch (status.state) {
    case "not_set_up":
      return { line: "Updates are not set up in this build." };
    case "not_checked":
      return { line: status.auto_update === false ? `${mine} · Updates are off` : `${mine} · Not checked yet` };
    case "checking":
      return { line: `${mine} · Checking for updates…` };
    case "up_to_date":
      return { line: `${mine} · Up to date` };
    case "available":
      if (status.auto_update === false) return { line: `${mine} · Updates are off`, detail: `Refab ${status.release.version} is available.` };
      return { line: `Updating to ${status.release.version} when the printers are idle` };
    case "waiting_for_idle":
      if (status.auto_update === false) return { line: `${mine} · Updates are off`, detail: `Refab ${status.release.version} is available.` };
      return { line: `Updating to ${status.release.version} when the printers are idle`, detail: status.reason ?? undefined };
    case "downloading":
    case "installing":
      return { line: `Installing ${status.release.version}…`, detail: "Refab closes and opens again by itself." };
    case "could_not_check":
      return { line: "Update could not be checked", detail: status.message };
    case "not_installed":
      return { line: "Update not installed", detail: status.message };
  }
}

/** Settings → Updates: the status line and `Check now`. */
export function Updates() {
  const api = useApi();
  const status = useUpdate();
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);

  const check = () => {
    setBusy(true);
    setResult(null);
    api
      .checkForUpdates()
      .then(publishUpdate, (e: unknown) => setResult({ ok: false, text: errorMessage(e) }))
      .finally(() => setBusy(false));
  };

  if (!status) {
    return (
      <section className="card" aria-label="Updates">
        <h2>Updates</h2>
        <p className="muted">Checking…</p>
      </section>
    );
  }

  const notSetUp = status.state === "not_set_up";
  const working = status.state === "checking" || status.state === "downloading" || status.state === "installing";
  const { line, detail } = updateStatusLine(status);
  const checked = status.state === "up_to_date" || status.state === "could_not_check" ? checkedWord(status.last_checked_ms) : null;

  return (
    <section className="card" aria-label="Updates">
      <h2>Updates</h2>
      <p data-testid="update-status">
        <strong>{line}</strong>
      </p>
      {detail && <p className="muted">{detail}</p>}
      {checked && <p className="muted small">{checked}</p>}
      {result && (
        <p className={result.ok ? "ok" : "error"} role={result.ok ? "status" : "alert"}>
          {result.text}
        </p>
      )}
      <p className="muted small">Updates install by themselves while every printer is idle, never during a print or while a print waits for you.</p>
      <div className="row">
        <button type="button" disabled={busy || notSetUp || working} onClick={onPress(check)}>
          Check now
        </button>
      </div>
    </section>
  );
}
