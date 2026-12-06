// The human-only cards (safety-policy.md, "Human-only actions"; ADR-0022).
// The Assistant places them by ID only. Each view reads what it shows from
// the server by that ID, and each of its buttons acts only from a click in
// this window: the click's press goes with the window's own command or
// `api` route (press.ts), checked again in Rust, and the server and the
// bridge decide every rule. Nothing here goes through the socket, and the
// Assistant learns the outcome only from the server.

import { useState, type FormEvent } from "react";
import { isFinal, SAFETY_LIMITS_NOTE, stateText, type ApprovalRequestRecord } from "@refab/client";
import type { DesignInfo, DesignVersionInfo } from "../../../../../mobile/src/a2ui/core/design.ts";
import { errorMessage, errorOfAnswer } from "../../api";
import { useApi, useServer } from "../../context";
import { useLive } from "../../live";
import { ApprovalBand } from "../../pages/NeedsYou";
import { ProfileForm } from "../../pages/ProfileForm";
import { onPress } from "../../press";
import { ApprovalModeSection } from "../../components/AutoApprove";
import { Result } from "../../ui";
import { profileLines } from "../../words";
import { CardFrame, Loading, idOf, readJson, useLoad, type CardProps } from "./kit";
import { AssistantSettingsCard } from "./settings";

export type Outcome = { ok: boolean; text: string } | null;

/** Runs a human-only call from a press and reports it in one line. */
export function useAct(after?: () => void) {
  const live = useLive();
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<Outcome>(null);
  const run = (call: () => Promise<unknown>, done: string) => {
    setBusy(true);
    setResult(null);
    call()
      .then(
        () => setResult({ ok: true, text: done }),
        (e: unknown) => setResult({ ok: false, text: errorMessage(e) }),
      )
      .finally(() => {
        setBusy(false);
        live.refresh();
        after?.();
      });
  };
  return { busy, result, run };
}

const APPROVAL_OUTCOME: Record<string, string> = {
  approved: "Approved.",
  denied: "Not printed.",
  expired: "This request expired. Ask the Assistant again to print it.",
};

export function ApprovalCardView({ node }: CardProps) {
  const server = useServer();
  const id = idOf(node, "approvalRequestId");
  const { data, error } = useLoad<ApprovalRequestRecord>(() => server.getApprovalRequest(id), id);
  if (!data) {
    return (
      <CardFrame label="A print waits for your OK">
        <Loading error={error} />
      </CardFrame>
    );
  }
  return (
    <CardFrame label={`${data.job_name} needs your OK`} title="Needs your OK">
      {data.status === "pending" ? (
        <ApprovalBand jobId={data.job_id} approvalRequestId={id} jobName={data.job_name} printerName={data.printer_name} />
      ) : (
        <p>
          <strong>{data.job_name}</strong> <span className="muted">on {data.printer_name}</span> · {APPROVAL_OUTCOME[data.status] ?? "Decided."}
        </p>
      )}
    </CardFrame>
  );
}

/**
 * BedClearCard (G-09; app-socket.md, "Bed-clear in the chat"): an approved
 * job waiting for bed-clear, read by its ID. `Confirm and start` waits for
 * the tick and sends `POST /v1/jobs/{job_id}/bed-clear` with this click's
 * press; a job no longer waiting shows its state in words.
 */
export function BedClearCardView({ node }: CardProps) {
  const server = useServer();
  const id = idOf(node, "jobId");
  const { data, error, reload } = useLoad(() => server.getJob(id as never), id);
  const [clear, setClear] = useState(false);
  const { busy, result, run } = useAct(reload);
  if (!data) {
    return (
      <CardFrame label="A print waits for the bed check">
        <Loading error={error} />
      </CardFrame>
    );
  }
  const tick = `bed-clear-card-${id}`;
  return (
    <CardFrame label={`${data.name} waits for the bed check`} title="Check the bed">
      <p>
        <strong>{data.name}</strong> <span className="muted">on {data.printer_name ?? "a removed printer"}</span>
      </p>
      {data.state === "awaiting_bed_clear" ? (
        <>
          <p className="muted small">Check the bed before it starts</p>
          <label className="tick" htmlFor={tick}>
            <input id={tick} type="checkbox" checked={clear} onChange={(e) => setClear(e.target.checked)} />
            The bed is clear
          </label>
          <div className="card-actions">
            <button
              type="button"
              className="primary"
              disabled={busy || !clear}
              onClick={onPress(() => run(() => server.confirmBedClear(id as never), "Starting."))}
            >
              Confirm and start
            </button>
          </div>
        </>
      ) : (
        <p className="muted small">{stateText(data.state)}</p>
      )}
      <Result result={result} />
    </CardFrame>
  );
}

export function CancelJobView({ node, pinned }: CardProps & { pinned?: boolean }) {
  const server = useServer();
  const id = idOf(node, "jobId");
  const { data, error, reload } = useLoad(() => server.getJob(id as never), id);
  const [asking, setAsking] = useState(false);
  const { busy, result, run } = useAct(reload);
  const body = !data ? (
    <Loading error={error} />
  ) : isFinal(data.state) ? (
    <p className="muted small">
      {data.name}: {stateText(data.state)}
    </p>
  ) : asking ? (
    <div className="confirm" role="group" aria-label={`Cancel ${data.name}?`}>
      <span>Cancel {data.name}? The printer stops this print.</span>
      <button type="button" className="outlined" onClick={() => setAsking(false)}>
        Keep printing
      </button>
      <button
        type="button"
        className="danger"
        disabled={busy}
        onClick={onPress(() => {
          setAsking(false);
          run(() => server.cancelJob(id as never), "Cancelled.");
        })}
      >
        Cancel print
      </button>
    </div>
  ) : (
    <div className="card-actions">
      <button type="button" className="outlined" disabled={busy} onClick={() => setAsking(true)}>
        Cancel print
      </button>
    </div>
  );
  if (pinned) {
    return (
      <div className="pinned" aria-label="Cancel">
        {body}
        <Result result={result} />
      </div>
    );
  }
  return (
    <CardFrame label={data ? `Cancel ${data.name}` : "Cancel a print"}>
      {data && !isFinal(data.state) && (
        <p>
          <strong>{data.name}</strong> <span className="muted">{data.printer_name ? `on ${data.printer_name}` : ""}</span>
        </p>
      )}
      {body}
      <Result result={result} />
    </CardFrame>
  );
}

export function StopPrinterView({ node }: CardProps) {
  const server = useServer();
  const tray = useApi();
  const id = idOf(node, "printerId");
  const { data, error } = useLoad(() => server.getPrinter(id as never), id);
  const [result, setResult] = useState<Outcome>(null);
  const [busy, setBusy] = useState(false);
  const stop = () => {
    setBusy(true);
    setResult(null);
    tray
      .stopPrinter(id)
      .then(
        (r) => setResult({ ok: r.accepted, text: r.accepted ? "Stopped." : r.detail }),
        (e: unknown) => setResult({ ok: false, text: errorMessage(e) }),
      )
      .finally(() => setBusy(false));
  };
  return (
    <CardFrame label={data ? `Stop ${data.name}` : "Stop a printer"}>
      {data ? (
        <div className="card-actions">
          <span>{data.name}</span>
          <button type="button" className="danger" disabled={busy} aria-label={`Stop ${data.name}`} onClick={onPress(stop)}>
            Stop
          </button>
        </div>
      ) : (
        <Loading error={error} />
      )}
      <Result result={result} />
    </CardFrame>
  );
}

export function KillSwitchView(_props: CardProps) {
  const tray = useApi();
  const live = useLive();
  const [asking, setAsking] = useState(false);
  const { busy, result, run } = useAct();
  const engaged = live.frame?.killSwitch?.engaged === true;
  return (
    <CardFrame label="Stop everything">
      {engaged ? (
        <p>Kill switch on. Release it from the sidebar when you are ready.</p>
      ) : asking ? (
        <div className="confirm" role="group" aria-label="Stop everything?">
          <span>Stop every print and pause every agent?</span>
          <button type="button" className="outlined" onClick={() => setAsking(false)}>
            Keep going
          </button>
          <button
            type="button"
            className="danger"
            disabled={busy}
            onClick={onPress(() => {
              setAsking(false);
              run(() => tray.killSwitch(), "Kill switch on.");
            })}
          >
            Stop everything
          </button>
        </div>
      ) : (
        <div className="card-actions">
          <button type="button" className="danger" onClick={() => setAsking(true)}>
            Stop everything
          </button>
        </div>
      )}
      <Result result={result} />
    </CardFrame>
  );
}

export function SecureInputView({ node }: CardProps) {
  const server = useServer();
  const tray = useApi();
  const id = idOf(node, "printerId");
  const { data, error } = useLoad(() => server.getPrinter(id as never), id);
  const [code, setCode] = useState("");
  const { busy, result, run } = useAct();
  const fieldId = `access-code-${node.id}-${id}`;
  const save = (e: FormEvent) => {
    e.preventDefault();
    const value = code;
    setCode("");
    run(() => tray.setAccessCode(id, value), "Saved. The code is stored encrypted on this PC.");
  };
  return (
    <CardFrame label={data ? `${data.name}: access code` : "A printer's access code"} title={data ? `${data.name}: access code` : undefined}>
      {!data && <Loading error={error} />}
      <form className="row" onSubmit={onPress(save)}>
        <label htmlFor={fieldId}>Access code</label>
        <input id={fieldId} type="password" autoComplete="off" spellCheck={false} value={code} onChange={(e) => setCode(e.target.value)} />
        <button type="submit" disabled={busy || !data || !code.trim()}>
          Save
        </button>
      </form>
      <p className="muted small">Typed here, it goes straight to this PC's encrypted store. The Assistant never sees it.</p>
      <Result result={result} />
    </CardFrame>
  );
}

interface SettingsDoc {
  version: number;
  resolved: { approval_mode?: string; safety?: { max_nozzle_c?: number | null; max_bed_c?: number | null } };
}

function SafetyLimitsSection({ printerId }: { printerId: string }) {
  const server = useServer();
  const { data, error, reload } = useLoad(() => server.getPrinterSettings(printerId as never) as Promise<unknown> as Promise<SettingsDoc>, printerId);
  const [nozzle, setNozzle] = useState<string | null>(null);
  const [bed, setBed] = useState<string | null>(null);
  const { busy, result, run } = useAct(reload);
  if (!data) return <Loading error={error} />;
  const n = nozzle ?? String(data.resolved.safety?.max_nozzle_c ?? "");
  const b = bed ?? String(data.resolved.safety?.max_bed_c ?? "");
  const save = (e: FormEvent) => {
    e.preventDefault();
    const nz = Number(n);
    const bd = Number(b);
    if (n.trim() === "" || b.trim() === "" || !Number.isFinite(nz) || !Number.isFinite(bd)) return;
    run(
      () => server.changePrinterSettings(printerId as never, { set: { "safety.max_nozzle_c": nz, "safety.max_bed_c": bd }, base_version: data.version } as never),
      "Saved.",
    );
  };
  return (
    <form className="stack" onSubmit={onPress(save)}>
      <p className="muted small">{SAFETY_LIMITS_NOTE}</p>
      <div className="field-row">
        <div className="field">
          <label htmlFor={`nozzle-${printerId}`}>Refab's nozzle limit</label>
          <span className="with-unit">
            <input id={`nozzle-${printerId}`} inputMode="decimal" value={n} onChange={(e) => setNozzle(e.target.value)} />
            <span className="muted">°</span>
          </span>
        </div>
        <div className="field">
          <label htmlFor={`bed-${printerId}`}>Refab's bed limit</label>
          <span className="with-unit">
            <input id={`bed-${printerId}`} inputMode="decimal" value={b} onChange={(e) => setBed(e.target.value)} />
            <span className="muted">°</span>
          </span>
        </div>
      </div>
      <div className="card-actions">
        <button type="submit" className="primary" disabled={busy}>
          Save
        </button>
      </div>
      <Result result={result} />
    </form>
  );
}

function MachineProfileSection({ printerId }: { printerId: string }) {
  const server = useServer();
  const { data, error, reload } = useLoad(() => server.getPrinterProfile(printerId as never), printerId);
  const [editing, setEditing] = useState(false);
  if (!data) return <Loading error={error} />;
  return (
    <>
      <table className="facts-table" aria-label="This printer">
        <tbody>
          {profileLines(data).map((l) => (
            <tr key={l.label}>
              <th scope="row">{l.label}</th>
              <td>{l.value}</td>
              <td className="muted small">{l.source}</td>
            </tr>
          ))}
        </tbody>
      </table>
      <div className="card-actions">
        <button type="button" className="primary" onClick={() => setEditing(true)}>
          Edit
        </button>
      </div>
      {editing && (
        <ProfileForm
          printerId={printerId}
          profile={data}
          onClose={() => setEditing(false)}
          onSaved={() => {
            setEditing(false);
            reload();
          }}
        />
      )}
    </>
  );
}

export function SettingsCardView(props: CardProps) {
  const section = idOf(props.node, "section");
  // The Assistant's settings and a proposal (M1-32): settings.tsx.
  if (section === "assistant" || section === "proposal") return <AssistantSettingsCard {...props} />;
  return <PrinterSettingsCardView {...props} />;
}

function PrinterSettingsCardView({ node, open }: CardProps) {
  const server = useServer();
  const printerId = idOf(node, "printerId");
  const section = idOf(node, "section");
  const { data } = useLoad(() => server.getPrinter(printerId as never), printerId);
  const title = { approval_mode: "Approval", safety_limits: "Safety limits", machine_profile: "This printer" }[section] ?? "Settings";
  const body =
    section === "approval_mode" ? (
      <ApprovalModeSection printerId={printerId} printerName={data?.name} />
    ) : section === "safety_limits" ? (
      <SafetyLimitsSection printerId={printerId} />
    ) : section === "machine_profile" ? (
      <MachineProfileSection printerId={printerId} />
    ) : (
      <div className="card-actions">
        <button type="button" className="outlined" onClick={() => open({ printerId })}>
          Open the printer
        </button>
      </div>
    );
  return (
    <CardFrame label={`${data?.name ?? "A printer"}: ${title}`} title={data ? `${data.name}: ${title}` : title}>
      {body}
    </CardFrame>
  );
}

export function CaptureCardView({ node }: CardProps) {
  const tray = useApi();
  const id = idOf(node, "designId");
  const { data, error } = useLoad(() => readJson<{ design: DesignInfo }>(tray, `/v1/designs/${encodeURIComponent(id)}`), id);
  if (!data) {
    return (
      <CardFrame label="Photos of an object">
        <Loading error={error} />
      </CardFrame>
    );
  }
  const d = data.design;
  const c = d.capture;
  return (
    <CardFrame label={`Photos of ${d.name}`} title={`Photos of ${d.name}`}>
      {c && (
        <p>
          {c.photos} of at least {c.min_photos} photos
          {c.scale_bar_mm ? `, check bar ${c.scale_bar_mm} mm` : ""}.
        </p>
      )}
      <p className="muted small">
        {d.state === "capturing"
          ? "Take the photos with the Refab app on your phone: it guides you around the object on the scale card."
          : "The photos are in. The Assistant tells you when the model is ready."}
      </p>
    </CardFrame>
  );
}

export function ApproveDesignView({ node }: CardProps) {
  const tray = useApi();
  const id = idOf(node, "designVersionId");
  const { data, error, reload } = useLoad(async () => {
    const { version } = await readJson<{ version: DesignVersionInfo }>(tray, `/v1/design-versions/${encodeURIComponent(id)}`);
    const { design } = await readJson<{ design: DesignInfo }>(tray, `/v1/designs/${encodeURIComponent(version.design_id)}`);
    return { version, design };
  }, id);
  const { busy, result, run } = useAct(reload);
  if (!data) {
    return (
      <CardFrame label="Approve a design">
        <Loading error={error} />
      </CardFrame>
    );
  }
  const { version, design } = data;
  const may = version.state === "built" && design.state === "review" && design.latest_version === version.version;
  const approve = async () => {
    const answer = await tray.api({ method: "POST", path: `/v1/design-versions/${encodeURIComponent(id)}/approve`, body: "{}" });
    if (answer.status >= 300) throw errorOfAnswer(answer);
  };
  return (
    <CardFrame label={`Approve ${design.name}, version ${version.version}`}>
      {version.state === "approved" ? (
        <p>
          {design.name}, version {version.version}: approved for printing.
        </p>
      ) : may ? (
        <div className="card-actions">
          <span>
            {design.name}, version {version.version}
          </span>
          <button type="button" className="primary" disabled={busy} onClick={onPress(() => run(approve, "Approved for printing."))}>
            Approve for printing
          </button>
        </div>
      ) : (
        <p className="muted small">This version cannot be approved now.</p>
      )}
      <p className="muted small">Each print still needs its own OK.</p>
      <Result result={result} />
    </CardFrame>
  );
}
