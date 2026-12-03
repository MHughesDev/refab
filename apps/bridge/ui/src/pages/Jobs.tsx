// Jobs (desktop-app.md, "Jobs"; W-04): every print, filtered and searched,
// with a detail panel and its timeline.
//
// `Print a file` and `Print again` are the tray's own commands: Rust
// uploads (for a new file), creates the job and asks for approval, exactly
// as the Assistant would. Neither approves, ticks the bed-clear box or skips
// a check: the approval then waits in `Needs your OK` like any other. The
// detail panel's Approve and Not now are the same human-only band as Home's.

import { useCallback, useEffect, useMemo, useState } from "react";
import { JOB_GROUPS, isFinal, routingNote, stateText, type JobRecord } from "@refab/client";
import { errorMessage, type DeskJob } from "../api";
import { useApi, useServer } from "../context";
import { useLive } from "../live";
import { onPress } from "../press";
import type { ActivityRecord } from "../server";
import { PageHeader, Panel, Result } from "../ui";
import { actionWord, clock, durationWord, whoWord } from "../words";
import { ApprovalBand } from "./NeedsYou";

/** The filter pills, in order. */
export const JOB_FILTERS = [
  { id: "all", label: "All" },
  { id: "waiting", label: "Needs your OK" },
  { id: "active", label: "Printing" },
  { id: "queued", label: "Up next" },
  { id: "finished", label: "Finished" },
] as const;

export type JobFilter = (typeof JOB_FILTERS)[number]["id"];

/** The group a job state belongs to (a state the window does not know is under Printing). */
export function groupOf(state: string): Exclude<JobFilter, "all"> {
  return (JOB_GROUPS.find((g) => g.states.includes(state))?.id ?? "active") as Exclude<JobFilter, "all">;
}

/** The jobs a filter, a printer and a search keep, newest first. */
export function filterJobs(jobs: readonly JobRecord[], filter: JobFilter, printerId: string, search: string): JobRecord[] {
  const q = search.trim().toLowerCase();
  return jobs.filter(
    (j) =>
      (filter === "all" || groupOf(j.state) === filter) &&
      (!printerId || j.printer_id === printerId) &&
      (!q || j.name.toLowerCase().includes(q) || (j.printer_name ?? "").toLowerCase().includes(q)),
  );
}

/** What `Print a file` or `Print again` did, in one line. */
export function askedWord(job: DeskJob): string {
  switch (job.state) {
    case "awaiting_approval":
      return `${job.name} is waiting for your OK in Needs your OK.`;
    case "queued":
      return `${job.name} is up next.`;
    case "failed":
      return job.reason ? `${job.name} could not be prepared: ${job.reason}` : `${job.name} could not be prepared.`;
    default:
      return `${job.name}: ${stateText(job.state).toLowerCase()}.`;
  }
}

function PrintAFile() {
  const tray = useApi();
  const live = useLive();
  const printers = live.frame?.items ?? [];
  const [printerId, setPrinterId] = useState("");
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);
  const chosen = printerId || (printers.length === 1 ? printers[0].printerId : "");
  const print = async () => {
    setBusy(true);
    setResult(null);
    try {
      const job = await tray.printFile(chosen);
      if (job) setResult({ ok: job.state !== "failed", text: askedWord(job) });
    } catch (e) {
      setResult({ ok: false, text: errorMessage(e) });
    } finally {
      setBusy(false);
      live.refresh();
    }
  };
  return (
    <div className="row">
      {printers.length > 1 && (
        <select aria-label="Printer to print on" value={printerId} onChange={(e) => setPrinterId(e.target.value)}>
          <option value="">Choose a printer…</option>
          {printers.map((p) => (
            <option key={p.printerId} value={p.printerId}>
              {p.name}
            </option>
          ))}
        </select>
      )}
      <button type="button" className="primary" disabled={busy || !chosen} onClick={onPress(() => void print())}>
        Print a file
      </button>
      <Result result={result} />
    </div>
  );
}

/** Why a job ended, for people (jobs-api.md, "Job": `reason`). */
function reasonOf(job: JobRecord): string | null {
  const reason = (job as JobRecord & { reason?: string | null }).reason;
  return typeof reason === "string" && reason ? reason : null;
}

/** The job's timeline: when it was created, then what the activity log says about it. */
function Timeline({ job }: { job: JobRecord }) {
  const server = useServer();
  const live = useLive();
  const [entries, setEntries] = useState<ActivityRecord[] | null>(null);
  useEffect(() => {
    let gone = false;
    server
      .activityPage({ limit: 500, printer_id: job.printer_id ?? undefined })
      .then(
        (page) => !gone && setEntries(page.activity.filter((e) => e.subject === job.job_id).reverse()),
        () => !gone && setEntries([]),
      );
    return () => {
      gone = true;
    };
  }, [server, job.job_id, job.printer_id, job.state]);
  const names = useMemo(
    () => ({
      phones: new Map((live.phones ?? []).map((p) => [p.phone_id, p.name])),
      agents: new Map<string, { name: string; kind: string }>(),
    }),
    [live.phones],
  );
  return (
    <ol className="stack" aria-label="Timeline">
      <li>
        <span className="muted small">{clock(job.created_at) ?? ""}</span> Added
      </li>
      {(entries ?? []).map((e) => (
        <li key={e.activity_id}>
          <span className="muted small">{clock(e.at) ?? ""}</span> {actionWord(e.action)}{" "}
          <span className="muted">· {whoWord(e, names)}</span>
        </li>
      ))}
      {isFinal(job.state) && (
        <li>
          <span className="muted small">{clock(job.updated_at) ?? ""}</span> {stateText(job.state)}
          {reasonOf(job) ? <span className="muted"> · {reasonOf(job)}</span> : null}
        </li>
      )}
    </ol>
  );
}

function Detail({ job, onClose, onChanged }: { job: JobRecord; onClose: () => void; onChanged: () => void }) {
  const tray = useApi();
  const server = useServer();
  const [file, setFile] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [confirmCancel, setConfirmCancel] = useState(false);
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);
  const fileId = (job as JobRecord & { file_id?: string }).file_id;
  useEffect(() => {
    let gone = false;
    if (fileId)
      server.fileFacts(fileId).then(
        (f) => !gone && setFile(f.name),
        () => !gone && setFile(null),
      );
    return () => {
      gone = true;
    };
  }, [server, fileId]);
  const run = async (call: () => Promise<string>) => {
    setBusy(true);
    setResult(null);
    try {
      setResult({ ok: true, text: await call() });
    } catch (e) {
      setResult({ ok: false, text: errorMessage(e) });
    } finally {
      setBusy(false);
      onChanged();
    }
  };
  return (
    <Panel title={job.name} onClose={onClose}>
      <dl className="facts">
        <dt>Status</dt>
        <dd>{stateText(job.state)}</dd>
        <dt>Printer</dt>
        <dd>
          {job.printer_name ?? "Removed"}
          {routingNote(job) && <span className="muted"> · {routingNote(job)}</span>}
        </dd>
        <dt>File</dt>
        <dd>{file ?? "Reading…"}</dd>
      </dl>
      {job.state === "awaiting_approval" && job.approval_request_id && (
        <ApprovalBand jobId={job.job_id} approvalRequestId={job.approval_request_id} jobName={job.name} printerName={job.printer_name ?? ""} />
      )}
      <h3>Timeline</h3>
      <Timeline job={job} />
      <div className="row">
        {!isFinal(job.state) &&
          (confirmCancel ? (
            <>
              <button
                type="button"
                className="danger"
                disabled={busy}
                onClick={onPress(() =>
                  void run(async () => {
                    await server.cancelJob(job.job_id);
                    setConfirmCancel(false);
                    return `${job.name} cancelled.`;
                  }),
                )}
              >
                Cancel {job.name}
              </button>
              <button type="button" onClick={() => setConfirmCancel(false)}>
                Keep it
              </button>
            </>
          ) : (
            <button type="button" className="outlined" onClick={() => setConfirmCancel(true)}>
              Cancel
            </button>
          ))}
        {isFinal(job.state) && job.printer_id && (
          <button
            type="button"
            className="outlined"
            disabled={busy}
            onClick={onPress(() => void run(async () => askedWord(await tray.printAgain(job.job_id))))}
          >
            Print again
          </button>
        )}
      </div>
      <Result result={result} />
    </Panel>
  );
}

export function JobsPage() {
  const server = useServer();
  const live = useLive();
  const [jobs, setJobs] = useState<JobRecord[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [filter, setFilter] = useState<JobFilter>("all");
  const [printerId, setPrinterId] = useState("");
  const [search, setSearch] = useState("");
  const [selected, setSelected] = useState<string | null>(null);

  const load = useCallback(() => {
    server.allJobs().then(
      (j) => {
        setJobs(j);
        setError(null);
      },
      (e: unknown) => setError(errorMessage(e)),
    );
  }, [server]);
  useEffect(load, [load, live.eventSeq]);

  const shown = filterJobs(jobs ?? [], filter, printerId, search);
  const items = live.frame?.items ?? [];
  const progress = (j: JobRecord): string => {
    const item = items.find((i) => i.printerId === j.printer_id);
    if (groupOf(j.state) === "active" && item?.progressPct !== undefined) {
      const left = durationWord(item.etaS);
      return `${Math.round(item.progressPct)}%${left ? ` · ${left} left` : ""}`;
    }
    return "";
  };
  const current = (jobs ?? []).find((j) => j.job_id === selected) ?? null;
  const count = (f: JobFilter) => filterJobs(jobs ?? [], f, "", "").length;

  return (
    <>
      <PageHeader title="Jobs" actions={<PrintAFile />} />
      <div className="row" role="group" aria-label="Show">
        {JOB_FILTERS.map((f) => (
          <button key={f.id} type="button" className={`pill${filter === f.id ? " on" : ""}`} aria-pressed={filter === f.id} onClick={() => setFilter(f.id)}>
            {f.label}
            {f.id !== "all" && jobs ? ` ${count(f.id)}` : ""}
          </button>
        ))}
        <input type="search" aria-label="Search jobs" placeholder="Search" value={search} onChange={(e) => setSearch(e.target.value)} />
        {items.length > 1 && (
          <select aria-label="Printer" value={printerId} onChange={(e) => setPrinterId(e.target.value)}>
            <option value="">Every printer</option>
            {items.map((p) => (
              <option key={p.printerId} value={p.printerId}>
                {p.name}
              </option>
            ))}
          </select>
        )}
      </div>
      {error && <p className="error">{error}</p>}
      {jobs && shown.length === 0 && <p className="muted">{jobs.length === 0 ? "No prints yet. Print a file to start." : "Nothing here."}</p>}
      {shown.length > 0 && (
        <table className="table" aria-label="Jobs">
          <thead>
            <tr>
              <th scope="col">Job</th>
              <th scope="col">Printer</th>
              <th scope="col">Status</th>
              <th scope="col">Progress</th>
              <th scope="col">Material</th>
              <th scope="col">Added</th>
            </tr>
          </thead>
          <tbody>
            {shown.map((j) => (
              <tr key={j.job_id} aria-selected={selected === j.job_id}>
                <td>
                  <button type="button" className="link" onClick={() => setSelected(j.job_id)}>
                    {j.name}
                  </button>
                </td>
                <td>
                  {j.printer_name ?? "Removed"}
                  {!isFinal(j.state) && routingNote(j) && <div className="muted small">{routingNote(j)}</div>}
                </td>
                <td>{stateText(j.state)}</td>
                <td className="muted">{progress(j)}</td>
                <td className="muted">Not stated</td>
                <td className="muted nowrap">{clock(j.created_at) ?? ""}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      {current && <Detail key={current.job_id} job={current} onClose={() => setSelected(null)} onChanged={load} />}
    </>
  );
}
