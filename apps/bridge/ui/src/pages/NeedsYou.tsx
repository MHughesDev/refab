// `Needs your OK` (desktop-app.md, Home): each approval waiting, the bed
// check a print waits for at start, and a fault pause that needs a person.
// Every button here is a human-only action: it runs only from its own
// click, with that click's press, straight to the server through Rust
// (safety-policy.md, "Human-only actions"). Nothing here is ever done by
// a timer, a shortcut or an agent.

import { useEffect, useState } from "react";
import { approvalsWaiting, type ApprovalRequestRecord, type JobRecord } from "@refab/client";
import { useServer } from "../context";
import { useLive } from "../live";
import { onPress } from "../press";
import { Result } from "../ui";
import { durationWord } from "../words";

type Outcome = { ok: boolean; text: string } | null;

function messageOf(e: unknown): string {
  return e instanceof Error && e.message ? e.message : "That did not go through. Try again.";
}

/** Runs a human-only call and reports it in one line. */
function useAct() {
  const live = useLive();
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<Outcome>(null);
  const run = (call: () => Promise<unknown>, done: string) => {
    setBusy(true);
    setResult(null);
    call()
      .then(
        () => setResult({ ok: true, text: done }),
        (e: unknown) => setResult({ ok: false, text: messageOf(e) }),
      )
      .finally(() => {
        setBusy(false);
        live.refresh();
      });
  };
  return { busy, result, run };
}

const FAULTS: Record<string, string> = {
  runout: "Filament ran out",
  thermal: "Temperature problem",
  error: "Printer error",
  failed_print: "The print may have failed",
  interrupted: "The print was interrupted",
  panel: "Paused on the printer",
};

/** The approval card's facts: requested by, time, material, temperatures. */
export function approvalFacts(r: ApprovalRequestRecord): string {
  return [
    r.requested_by?.name ? `Asked by ${r.requested_by.name}` : undefined,
    durationWord(r.estimated_s),
    r.material && r.material !== "unknown" ? r.material : "Material not stated",
    `${r.nozzle_c}° / ${r.bed_c}°`,
  ]
    .filter(Boolean)
    .join(" · ");
}

export function ApprovalBand({ jobId, approvalRequestId, jobName, printerName }: { jobId: string; approvalRequestId: string; jobName: string; printerName: string }) {
  const server = useServer();
  const [request, setRequest] = useState<ApprovalRequestRecord | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [clear, setClear] = useState(false);
  const { busy, result, run } = useAct();
  useEffect(() => {
    let gone = false;
    server.getApprovalRequest(approvalRequestId).then(
      (r) => !gone && setRequest(r),
      (e: unknown) => !gone && setLoadError(messageOf(e)),
    );
    return () => {
      gone = true;
    };
  }, [server, approvalRequestId]);
  const needsTick = request?.bed_clear_required === true;
  const tickId = `bed-clear-${approvalRequestId}`;
  return (
    <div className="band" aria-label={`${jobName} needs your OK`}>
      <div className="band-text">
        <strong>{jobName}</strong> <span className="muted">on {printerName}</span>
        {request?.routed && <span className="muted"> · Picked for you</span>}
        <div className="muted small">{request ? approvalFacts(request) : (loadError ?? "Loading the details…")}</div>
      </div>
      {needsTick && (
        <label className="tick" htmlFor={tickId}>
          <input id={tickId} type="checkbox" checked={clear} onChange={(e) => setClear(e.target.checked)} />
          The bed is clear
        </label>
      )}
      <div className="band-actions">
        <button
          type="button"
          className="outlined"
          disabled={busy || !request}
          onClick={onPress(() => run(() => server.denyJob(jobId as never, { approval_request_id: approvalRequestId }), "Not printed."))}
        >
          Not now
        </button>
        <button
          type="button"
          className="primary"
          disabled={busy || !request || (needsTick && !clear)}
          title={needsTick && !clear ? "Tick “The bed is clear” first" : undefined}
          onClick={onPress(() =>
            run(
              () => server.approveJob(jobId as never, { approval_request_id: approvalRequestId, bed_clear_confirmed: needsTick ? clear : false }),
              "Approved.",
            ),
          )}
        >
          Approve
        </button>
      </div>
      {needsTick && !clear && <span className="muted small">Tick “The bed is clear” to approve.</span>}
      <Result result={result} />
    </div>
  );
}

export function BedClearBand({ job }: { job: JobRecord }) {
  const server = useServer();
  const [clear, setClear] = useState(false);
  const { busy, result, run } = useAct();
  const id = `bed-check-${job.job_id}`;
  return (
    <div className="band" aria-label={`${job.name} waits for the bed check`}>
      <div className="band-text">
        <strong>{job.name}</strong> <span className="muted">on {job.printer_name ?? "a removed printer"}</span>
        <div className="muted small">Check the bed before it starts</div>
      </div>
      <label className="tick" htmlFor={id}>
        <input id={id} type="checkbox" checked={clear} onChange={(e) => setClear(e.target.checked)} />
        The bed is clear
      </label>
      <div className="band-actions">
        <button
          type="button"
          className="primary"
          disabled={busy || !clear}
          onClick={onPress(() => run(() => server.confirmBedClear(job.job_id), "Starting."))}
        >
          Start
        </button>
      </div>
      <Result result={result} />
    </div>
  );
}

export function FaultBand({ job }: { job: JobRecord }) {
  const server = useServer();
  const { busy, result, run } = useAct();
  const reason = (job.pause_reason ?? "").replace(/^fault:/, "");
  return (
    <div className="band" aria-label={`${job.name} is paused`}>
      <div className="band-text">
        <strong>{job.name}</strong> <span className="muted">on {job.printer_name ?? "a removed printer"}</span>
        <div className="muted small">{FAULTS[reason] ?? "Paused"} · check the printer, then resume</div>
      </div>
      <div className="band-actions">
        <button type="button" className="primary" disabled={busy} onClick={onPress(() => run(() => server.resumeJob(job.job_id), "Resuming."))}>
          Resume
        </button>
      </div>
      <Result result={result} />
    </div>
  );
}

/** Everything waiting for this person, oldest approval first. */
export function NeedsYourOk() {
  const live = useLive();
  const jobs = live.frame?.jobs ?? null;
  const approvals = approvalsWaiting(jobs);
  const bedChecks = (jobs ?? []).filter((j) => j.state === "awaiting_bed_clear");
  const faults = (jobs ?? []).filter((j) => j.state === "paused" && (j.pause_reason ?? "").startsWith("fault:"));
  if (approvals.length + bedChecks.length + faults.length === 0) return null;
  return (
    <section className="card needs" aria-label="Needs your OK">
      <h2>Needs your OK</h2>
      {approvals.map((a) => (
        <ApprovalBand key={a.approvalRequestId} {...a} />
      ))}
      {bedChecks.map((j) => (
        <BedClearBand key={j.job_id} job={j} />
      ))}
      {faults.map((j) => (
        <FaultBand key={j.job_id} job={j} />
      ))}
    </section>
  );
}
