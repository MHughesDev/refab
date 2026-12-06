// A printer's page (desktop-app.md, "A printer"): two columns. Left: the
// status, the temperature chart, the controls, Up next and Recent prints.
// Right: This printer (the profile with its sources), Safety (with the
// allowed macros, G-09), Connection (with Reconnect, the tray's own command)
// and Remove printer. Every control is the person's own click. `Rename`
// (G-01) is in the header, beside the name.

import { useEffect, useState, type FormEvent } from "react";
import { chipOf, isFinal, leftLabel, printerJobs, printersNeedingYou, recentPrints, stateText, type JobRecord } from "@refab/client";
import { AllowedMacros } from "../components/AllowedMacros";
import { ApprovalModeSection } from "../components/AutoApprove";
import { AccessCodeField, AutoApproveBox, StopButton } from "../components/Printers";
import { useApi, useServer } from "../context";
import { useLive } from "../live";
import { onPress } from "../press";
import type { PrinterProfile } from "../server";
import { Card, PageHeader, Progress, Result, Status } from "../ui";
import { canReconnect, clock, profileLines, reconnectHint } from "../words";
import { connectionWord } from "./Printers";
import { ProfileForm } from "./ProfileForm";
import { TempChart } from "./TempChart";

type Outcome = { ok: boolean; text: string } | null;

function messageOf(e: unknown): string {
  if (e instanceof Error && e.message) return e.message;
  // A refused tray command answers `{code, message}` with words for a person.
  const message = (e as { message?: unknown } | null)?.message;
  return typeof message === "string" && message ? message : "That did not go through. Try again.";
}

/** Runs one press's call and reports it in one line. */
function useAct(after?: () => void) {
  const live = useLive();
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<Outcome>(null);
  const run = (call: () => Promise<unknown>, done: string) => {
    setBusy(true);
    setResult(null);
    call()
      .then(
        () => {
          setResult({ ok: true, text: done });
          after?.();
        },
        (e: unknown) => setResult({ ok: false, text: messageOf(e) }),
      )
      .finally(() => {
        setBusy(false);
        live.refresh();
      });
  };
  return { busy, result, run };
}

/** One heater's target, sent on `Set` (0 turns it off). */
function HeaterControl({ printerId, heater, label, cap, off }: { printerId: string; heater: "nozzle" | "bed"; label: string; cap: number | null; off: boolean }) {
  const server = useServer();
  const [value, setValue] = useState("");
  const { busy, result, run } = useAct();
  const id = `heat-${heater}-${printerId}`;
  const send = (target: number) => run(() => server.setTemperature(printerId as never, { heater, target_c: target }), target === 0 ? `${label} off.` : `${label} heating to ${target}°.`);
  const submit = (e: FormEvent) => {
    e.preventDefault();
    const v = Number(value);
    if (value.trim() === "" || !Number.isFinite(v) || v < 0) return;
    send(Math.round(v));
  };
  return (
    <form className="heater" onSubmit={onPress(submit)}>
      <label htmlFor={id}>{label}</label>
      <span className="with-unit">
        <input id={id} inputMode="numeric" autoComplete="off" value={value} onChange={(e) => setValue(e.target.value)} placeholder={cap ? `up to ${cap}` : undefined} />
        <span className="muted">°</span>
      </span>
      <button type="submit" className="outlined" disabled={off || busy || value.trim() === ""}>
        Heat
      </button>
      <button type="button" className="outlined" disabled={off || busy} onClick={onPress(() => send(0))}>
        Off
      </button>
      <Result result={result} />
    </form>
  );
}

/** The longest name (printers-api.md, "Renaming a printer"). */
export const NAME_MAX = 64;

/** A name `Save` may send: 1 to 64 characters once trimmed. */
export function nameSavable(name: string): boolean {
  const n = name.trim().length;
  return n >= 1 && n <= NAME_MAX;
}

/** `Rename`: the name in a field and `Save` (its own press); `Cancel` or Escape leaves it. */
function RenameForm({ printerId, name, onClose }: { printerId: string; name: string; onClose: () => void }) {
  const server = useServer();
  const live = useLive();
  const [draft, setDraft] = useState(name);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const id = `rename-${printerId}`;
  const save = (e: FormEvent) => {
    e.preventDefault();
    if (!nameSavable(draft)) return;
    setBusy(true);
    setError(null);
    server
      .renamePrinter(printerId as never, draft.trim())
      .then(
        () => {
          live.refresh();
          onClose();
        },
        (err: unknown) => setError(messageOf(err)),
      )
      .finally(() => setBusy(false));
  };
  return (
    <form
      className="row"
      aria-label="Rename"
      onSubmit={onPress(save)}
      onKeyDown={(e) => {
        if (e.key === "Escape") onClose();
      }}
    >
      <label htmlFor={id}>Name</label>
      <input id={id} value={draft} autoComplete="off" autoFocus spellCheck={false} onChange={(e) => setDraft(e.target.value)} />
      <button type="submit" className="primary" disabled={busy || !nameSavable(draft)}>
        Save
      </button>
      <button type="button" className="outlined" onClick={onClose}>
        Cancel
      </button>
      {error && <span className="error">{error}</span>}
    </form>
  );
}

function JobLine({ job, onCancel }: { job: JobRecord; onCancel?: () => void }) {
  return (
    <tr>
      <td>{job.name}</td>
      <td className="muted">{stateText(job.state)}</td>
      <td className="muted nowrap">{clock(job.updated_at ?? job.created_at) ?? ""}</td>
      {onCancel && (
        <td className="right">
          <button type="button" className="link danger-text" onClick={onPress(onCancel)}>
            Cancel
          </button>
        </td>
      )}
    </tr>
  );
}

export function PrinterPage({
  printerId,
  editFirst,
  onBack,
  onRemoved,
}: {
  printerId: string;
  /** Open the profile form at once (`Change something` after Add printer). */
  editFirst?: boolean;
  onBack: () => void;
  onRemoved: () => void;
}) {
  const live = useLive();
  const server = useServer();
  const item = live.frame?.items.find((i) => i.printerId === printerId);
  const record = live.frame?.printers.find((p) => p.printer_id === printerId);
  const row = live.rows.find((r) => r.printer_id === printerId);
  const [jobs, setJobs] = useState<JobRecord[] | null>(null);
  const [profile, setProfile] = useState<PrinterProfile | null>(null);
  const [profileSeq, setProfileSeq] = useState(0);
  const [editing, setEditing] = useState(editFirst === true);
  const [confirmRemove, setConfirmRemove] = useState(false);
  const [renaming, setRenaming] = useState(false);
  const controls = useAct();
  const reconnect = useAct();
  const tray = useApi();
  const remove = useAct(onRemoved);
  const cancel = useAct();
  const up = live.status?.server.state === "running";

  useEffect(() => {
    if (!up) return;
    let gone = false;
    server.listJobs({ printerId: printerId as never, limit: 50 }).then(
      (j) => !gone && setJobs(j),
      () => {},
    );
    return () => {
      gone = true;
    };
  }, [server, printerId, up, live.eventSeq]);

  useEffect(() => {
    if (!up) return;
    let gone = false;
    server.getPrinterProfile(printerId).then(
      (p) => !gone && setProfile(p),
      () => {},
    );
    return () => {
      gone = true;
    };
  }, [server, printerId, up, profileSeq, live.eventSeq]);

  if (!item) {
    return (
      <>
        <PageHeader title="Printer" crumbs={<button type="button" className="link" onClick={onBack}>Printers</button>} />
        <p className="muted">{live.frame ? "This printer is no longer here." : "Loading…"}</p>
      </>
    );
  }

  const needsYou = printersNeedingYou(live.frame?.jobs ?? null);
  const chip = chipOf(item, needsYou);
  const activeJobs = live.frame?.jobs?.filter((j) => j.printer_id === printerId) ?? [];
  const running = printerJobs(activeJobs).running[0];
  const queued = printerJobs(jobs ?? activeJobs).queued;
  const recent = recentPrints(jobs ?? [], 20);
  const paused = running?.state === "paused";
  const caps = profile?.temperature_caps;
  const network = record?.connection.kind === "network";
  const left = leftLabel(item.etaS);

  return (
    <>
      <PageHeader
        title={item.name}
        crumbs={
          <>
            <button type="button" className="link" onClick={onBack}>
              Printers
            </button>
            <span aria-hidden="true"> › </span>
            <span>{item.name}</span>
          </>
        }
        actions={
          <>
            <button type="button" className="outlined" aria-expanded={renaming} onClick={() => setRenaming(true)}>
              Rename
            </button>
            {running && !isFinal(running.state) && (
              <button
                type="button"
                className="outlined"
                disabled={controls.busy}
                onClick={onPress(() =>
                  paused
                    ? controls.run(() => server.resumeJob(running.job_id), "Resuming.")
                    : controls.run(() => server.pauseJob(running.job_id), "Pausing."),
                )}
              >
                {paused ? "Resume" : "Pause"}
              </button>
            )}
            {item.active && <StopButton printerId={printerId} label="Stop" name={item.name} />}
          </>
        }
      />
      {renaming && <RenameForm printerId={printerId} name={item.name} onClose={() => setRenaming(false)} />}
      <div className="two-col">
        <div className="col">
          <Card title="Status">
            <div className="status-line">
              <Status mark={chip.mark} word={chip.word === "Needs you" ? "Needs your OK" : item.stateLabel} />
              {!item.online && <span className="muted small">{item.lastSeenLabel}</span>}
            </div>
            {running && (
              <div className="card-job">
                <strong>{running.name}</strong>
                {item.progressPct !== undefined && (
                  <>
                    <Progress pct={item.progressPct} label={`${running.name} progress`} />
                    <span className="muted small">
                      {Math.round(item.progressPct)}%{left ? ` · ${left}` : ""}
                      {item.etaS !== undefined ? ` · ends ${clock(live.now / 1000 + item.etaS)}` : ""}
                      {item.layer !== undefined ? ` · Layer ${item.layer}` : ""}
                    </span>
                  </>
                )}
              </div>
            )}
            <TempChart readings={live.history[printerId] ?? []} now={live.now} />
          </Card>
          <Card title="Controls">
            <div className="controls">
              <HeaterControl printerId={printerId} heater="nozzle" label="Nozzle" cap={caps?.nozzle_c ?? null} off={!!running || !item.online} />
              <HeaterControl printerId={printerId} heater="bed" label="Bed" cap={caps?.bed_c ?? null} off={!!running || !item.online} />
              <div className="row">
                <button
                  type="button"
                  className="outlined"
                  disabled={controls.busy || item.active || !item.online}
                  title={item.active ? "Not while it is printing or heating" : undefined}
                  onClick={onPress(() => controls.run(() => server.homePrinter(printerId as never, { axes: ["x", "y", "z"] }), "Homing."))}
                >
                  Home all axes
                </button>
                <Result result={controls.result} />
              </div>
            </div>
          </Card>
          <Card title="Up next">
            {queued.length === 0 ? (
              <p className="muted">Nothing waiting.</p>
            ) : (
              <table className="table compact">
                <tbody>
                  {queued.map((j) => (
                    <JobLine key={j.job_id} job={j} onCancel={() => cancel.run(() => server.cancelJob(j.job_id), `${j.name} cancelled.`)} />
                  ))}
                </tbody>
              </table>
            )}
            <Result result={cancel.result} />
          </Card>
          <Card title="Recent prints">
            {recent.length === 0 ? (
              <p className="muted">No prints yet.</p>
            ) : (
              <table className="table compact">
                <tbody>
                  {recent.map((j) => (
                    <JobLine key={j.job_id} job={j} />
                  ))}
                </tbody>
              </table>
            )}
          </Card>
        </div>
        <div className="col">
          <Card
            title="This printer"
            actions={
              profile && (
                <button type="button" className="link" onClick={() => setEditing(true)}>
                  Edit
                </button>
              )
            }
          >
            {profile ? (
              <table className="table compact" aria-label="This printer">
                <tbody>
                  {profileLines(profile).map((l) => (
                    <tr key={l.id}>
                      <th scope="row">{l.label}</th>
                      <td>{l.value}</td>
                      <td className="muted small right">{l.source}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            ) : (
              <p className="muted">Reading…</p>
            )}
          </Card>
          <Card title="Safety">
            <ApprovalModeSection printerId={printerId} printerName={item.name} />
            <dl className="facts">
              <dt>Hottest nozzle allowed</dt>
              <dd>{caps?.nozzle_c ? `${caps.nozzle_c}°` : "Not set"}</dd>
              <dt>Hottest bed allowed</dt>
              <dd>{caps?.bed_c ? `${caps.bed_c}°` : "Not set"}</dd>
            </dl>
            <AllowedMacros printerId={printerId} />
            {row ? <AutoApproveBox printer={row} /> : <p className="muted small">The tick shows once the bridge reports this printer.</p>}
            <p className="muted small">Only you can change these, here or on a paired phone.</p>
          </Card>
          <Card title="Connection">
            <dl className="facts">
              <dt>How</dt>
              <dd>{connectionWord(record?.connection as never)}</dd>
              <dt>Last seen</dt>
              <dd>{item.online ? "Now" : item.lastSeenLabel}</dd>
            </dl>
            {row && (
              <div className="stack" data-testid="reconnect">
                {reconnectHint(row.state) && <p className="small">{reconnectHint(row.state)}</p>}
                {row.state?.kind === "error" && row.state.message && <p className="muted small">{row.state.message}</p>}
                <div className="row">
                  <button
                    type="button"
                    className="outlined"
                    disabled={reconnect.busy || !canReconnect(row.state)}
                    title={canReconnect(row.state) ? undefined : "Not while it is printing"}
                    onClick={onPress(() => reconnect.run(() => tray.reconnectPrinter(printerId), "Reconnecting to the printer."))}
                  >
                    Reconnect
                  </button>
                  <Result result={reconnect.result} />
                </div>
              </div>
            )}
            {network && <AccessCodeField printerId={printerId} />}
          </Card>
          <Card title="Remove printer">
            {confirmRemove ? (
              <div className="stack">
                <p>Remove {item.name}? Its past prints stay in Activity. You can add it again later.</p>
                <div className="row">
                  <button type="button" className="outlined" onClick={() => setConfirmRemove(false)}>
                    Keep it
                  </button>
                  <button
                    type="button"
                    className="danger"
                    disabled={remove.busy || item.active}
                    onClick={onPress(() => remove.run(() => server.removePrinter(printerId), `${item.name} removed.`))}
                  >
                    Remove
                  </button>
                </div>
              </div>
            ) : (
              <button type="button" className="outlined danger-text" disabled={item.active} onClick={() => setConfirmRemove(true)}>
                Remove printer
              </button>
            )}
            {item.active && <p className="muted small">Stop it first: a printer that is printing or heating cannot be removed.</p>}
            <Result result={remove.result} />
          </Card>
        </div>
      </div>
      {editing && profile && (
        <ProfileForm
          printerId={printerId}
          profile={profile}
          onClose={() => setEditing(false)}
          onSaved={() => {
            setEditing(false);
            setProfileSeq((s) => s + 1);
            live.refresh();
          }}
        />
      )}
    </>
  );
}
