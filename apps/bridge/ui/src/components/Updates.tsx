// Updates (releases.md, "Updates"; desktop-app.md, Settings → Updates and
// the PC panel). The window only shows the updater's state and passes the
// person's presses on: Rust checks the signature, refuses an install while
// a printer is in use, and stops the server and the bridge before the
// installer runs. Nothing is downloaded or installed without `Install` or
// `Install when idle`.

import { useEffect, useState, type ReactNode } from "react";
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
      return `Update available · ${status.release.version}`;
    case "waiting_for_idle":
      return `Installs when idle · ${status.release.version}`;
    case "downloading":
    case "installing":
      return `Installing ${status.release.version}`;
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

/** Settings → Updates. */
export function Updates() {
  const api = useApi();
  const status = useUpdate();
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);

  const run = (call: () => Promise<UpdateStatus>, done?: string) => {
    setBusy(true);
    setResult(null);
    call()
      .then(
        (s) => {
          publishUpdate(s);
          if (done) setResult({ ok: true, text: done });
        },
        (e: unknown) => setResult({ ok: false, text: errorMessage(e) }),
      )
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

  let body: ReactNode;
  switch (status.state) {
    case "not_set_up":
      body = <p className="muted">Updates are not set up in this build.</p>;
      break;
    case "not_checked":
      body = <p className="muted">Not checked yet.</p>;
      break;
    case "checking":
      body = <p className="muted">Checking for updates…</p>;
      break;
    case "up_to_date":
      body = <p>Refab is up to date.</p>;
      break;
    case "available":
      body = (
        <>
          <p>
            <strong>Update available · {status.release.version}</strong>
          </p>
          {status.release.notes && <p className="update-notes">{status.release.notes}</p>}
          <p className="muted small">Refab closes for a moment while it installs, then opens again. It installs only while no printer is in use.</p>
          <div className="row">
            <button type="button" className="primary" disabled={busy} onClick={onPress(() => run(() => api.installUpdate()))}>
              Install
            </button>
            <button
              type="button"
              className="outlined"
              disabled={busy}
              onClick={onPress(() => run(() => api.installUpdateWhenIdle(), "It installs when no printer is in use."))}
            >
              Install when idle
            </button>
          </div>
        </>
      );
      break;
    case "waiting_for_idle":
      body = (
        <>
          <p>
            <strong>Installs when idle · {status.release.version}</strong>
          </p>
          <p className="muted">{status.reason ? `Waiting: ${status.reason}` : "Waiting until no printer is in use."}</p>
          <div className="row">
            <button type="button" className="outlined" disabled={busy} onClick={onPress(() => run(() => api.cancelUpdateWait()))}>
              Don&apos;t wait
            </button>
          </div>
        </>
      );
      break;
    case "downloading":
    case "installing":
      body = <p>Installing {status.release.version}. Refab closes and opens again by itself.</p>;
      break;
    case "could_not_check":
      body = (
        <>
          <p>
            <strong>Update could not be checked</strong>
          </p>
          <p className="muted">{status.message}</p>
        </>
      );
      break;
    case "not_installed":
      body = (
        <>
          <p>
            <strong>Update not installed</strong>
          </p>
          <p className="muted">{status.message}</p>
        </>
      );
      break;
  }

  const checked = status.state === "up_to_date" || status.state === "could_not_check" ? checkedWord(status.last_checked_ms) : null;

  return (
    <section className="card" aria-label="Updates">
      <h2>Updates</h2>
      <p>Refab {status.version}</p>
      {body}
      {checked && <p className="muted small">{checked}</p>}
      {result && <p className={result.ok ? "ok" : "error"} role={result.ok ? "status" : "alert"}>{result.text}</p>}
      <div className="row">
        <button type="button" disabled={busy || notSetUp || working} onClick={onPress(() => run(() => api.checkForUpdates()))}>
          Check now
        </button>
      </div>
      <div className="row">
        <input
          id="update-check-daily"
          type="checkbox"
          checked={status.check_daily}
          disabled={busy || notSetUp}
          onChange={onPress((e) => {
            const on = e.target.checked;
            run(() => api.setUpdateCheckDaily(on));
          })}
        />
        <label htmlFor="update-check-daily">Check for updates daily</label>
      </div>
    </section>
  );
}
