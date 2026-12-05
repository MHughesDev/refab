// The approval mode of one printer (desktop-app.md, "Per-printer settings
// (M2)"; safety-policy.md, "Approval modes"; ADR-0047): the mode in words,
// both switches together, why the system last turned it off, and for
// `Start on its own` every limit and the standing bed-clear acknowledgment
// in its exact words, unticked until the person ticks it. Every save is the
// person's own click, sent as one settings change through the window's
// press; the server fills in who and when, and refuses anything else.

import { useEffect, useState, type FormEvent } from "react";
import { ackLine, ackWords, limitsChange, limitsForm, turnedOffLine, type LimitsForm, type SystemActivity } from "@refab/client";
import { useApi, useServer } from "../context";
import { useLive } from "../live";
import { onPress } from "../press";
import { Result } from "../ui";
import { errorMessage, type Grant } from "../api";
import { useLoad } from "../assistant/cards/kit";

export { ackLine, ackWords };

type Outcome = { ok: boolean; text: string } | null;

interface SettingsDoc {
  version: number;
  resolved: {
    approval_mode?: string;
    auto_approve?: { bed_clear_ack?: { at?: string } | null; max_jobs_per_day?: number; [key: string]: unknown };
  };
  local?: { allow_auto_approve?: boolean };
}

const MODE_WORDS: Record<string, string> = {
  always_ask: "Always ask me",
  auto_approve: "Start on its own",
};

/** The grants a person may put on the list: not revoked, the Refab Assistant first. */
function agentChoices(grants: Grant[]): Array<{ id: string; name: string }> {
  return grants
    .filter((g) => !g.revoked)
    .sort((a, b) => Number(b.kind === "assistant") - Number(a.kind === "assistant"))
    .map((g) => ({ id: g.agent_id, name: g.kind === "assistant" ? "Refab Assistant" : g.name }));
}

export function ApprovalModeSection({ printerId, printerName }: { printerId: string; printerName?: string }) {
  const server = useServer();
  const tray = useApi();
  const live = useLive();
  const { data: doc, error, reload } = useLoad(
    () => server.getPrinterSettings(printerId as never) as Promise<unknown> as Promise<SettingsDoc>,
    printerId,
  );
  const [grants, setGrants] = useState<Grant[]>([]);
  const [activity, setActivity] = useState<SystemActivity[]>([]);
  const [editing, setEditing] = useState(false);
  const [ack, setAck] = useState(false);
  const [form, setForm] = useState<LimitsForm | null>(null);
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<Outcome>(null);
  const version = doc?.version;
  useEffect(() => {
    // Names and the turned-off line only: the section works without them.
    Promise.resolve()
      .then(() => tray.grants())
      .then(setGrants, () => setGrants([]));
    Promise.resolve()
      .then(() => server.listSystemActivity(printerId as never))
      .then(setActivity, () => setActivity([]));
  }, [tray, server, printerId, version]);
  if (!doc) return error ? <p className="error">{error}</p> : <p className="muted">Loading…</p>;

  const name = printerName ?? "this printer";
  const mode = doc.resolved.approval_mode ?? "always_ask";
  const on = mode === "auto_approve";
  const pc = doc.local?.allow_auto_approve ?? false;
  const limits = form ?? limitsForm(doc.resolved.auto_approve);
  const edit = (patch: Partial<LimitsForm>) => setForm({ ...limits, ...patch });
  const checked = limitsChange(limits);
  const turnedOff = on ? null : turnedOffLine(activity, doc.version);
  const agents = agentChoices(grants);

  const run = (call: () => Promise<unknown>, done: string) => {
    setBusy(true);
    setResult(null);
    call()
      .then(
        () => {
          setResult({ ok: true, text: done });
          setEditing(false);
          setAck(false);
          setForm(null);
        },
        (e: unknown) => setResult({ ok: false, text: errorMessage(e) }),
      )
      .finally(() => {
        setBusy(false);
        live.refresh();
        reload();
      });
  };
  const turnOn = (e: FormEvent) => {
    e.preventDefault();
    if (!ack || !("change" in checked)) return;
    const { set, unset } = checked.change;
    run(
      () =>
        server.changePrinterSettings(printerId as never, {
          set: {
            ...set,
            approval_mode: "auto_approve",
            // The server stores the person and its own clock.
            "auto_approve.bed_clear_ack": true,
          },
          ...(unset.length > 0 ? { unset } : {}),
          base_version: doc.version,
        } as never),
      on ? "Renewed for 7 days." : "Saved: Start on its own.",
    );
  };
  const turnOff = () =>
    run(
      () => server.changePrinterSettings(printerId as never, { set: { approval_mode: "always_ask" }, base_version: doc.version } as never),
      "Saved: Always ask me.",
    );
  const field = (key: keyof Omit<LimitsForm, "agents">, label: string, hint: string) => (
    <div className="field" key={key}>
      <label htmlFor={`${key}-${printerId}`}>{label}</label>
      <input id={`${key}-${printerId}`} value={limits[key]} placeholder={hint} onChange={(e) => edit({ [key]: e.target.value })} />
    </div>
  );

  return (
    <div className="stack">
      <p>
        Approval: <strong>{MODE_WORDS[mode] ?? MODE_WORDS.always_ask}</strong>
      </p>
      <p className="muted small" data-testid={`switches-${printerId}`}>
        {`Auto-approve: ${on ? "on" : "off"} · This PC: ${pc ? "allowed" : "off"}`}
      </p>
      {on && <p className="muted small">{ackLine(doc.resolved.auto_approve?.bed_clear_ack?.at)}</p>}
      {turnedOff && <p className="muted small">{turnedOff}</p>}
      {!editing && (
        <div className="card-actions">
          {on ? (
            <>
              <button type="button" className="outlined" disabled={busy} onClick={() => setEditing(true)}>
                Renew
              </button>
              <button type="button" className="primary" disabled={busy} onClick={onPress(turnOff)}>
                Turn off
              </button>
            </>
          ) : (
            <button type="button" className="outlined" disabled={busy} onClick={() => setEditing(true)}>
              Start on its own…
            </button>
          )}
        </div>
      )}
      {editing && (
        <form className="stack" onSubmit={onPress(turnOn)}>
          <fieldset className="stack">
            <legend>Which assistants</legend>
            {agents.length === 0 && <p className="muted small">No assistants yet.</p>}
            {agents.map((a) => (
              <label className="tick" key={a.id}>
                <input
                  type="checkbox"
                  checked={limits.agents.includes(a.id)}
                  onChange={(e) =>
                    edit({ agents: e.target.checked ? [...limits.agents.filter((x) => x !== a.id), a.id] : limits.agents.filter((x) => x !== a.id) })
                  }
                />
                {a.name}
              </label>
            ))}
          </fieldset>
          {field("materials", "Materials", "PLA, PETG")}
          {field("maxNozzleC", "Hottest nozzle (°C)", "Up to the limit")}
          {field("maxBedC", "Hottest bed (°C)", "Up to the limit")}
          {field("maxDurationMin", "Longest print (minutes)", "Up to the limit")}
          {field("hoursFrom", "When: from (HH:MM)", "Any time")}
          {field("hoursTo", "When: to (HH:MM)", "Any time")}
          {field("perDay", "Prints a day", "5")}
          {"error" in checked && <p className="error small">{checked.error}</p>}
          <label className="tick">
            <input type="checkbox" checked={ack} onChange={(e) => setAck(e.target.checked)} />
            {ackWords(name)}
          </label>
          {!pc && <p className="muted small">On the PC: not allowed yet. Tick "Allow auto-approve" below.</p>}
          <div className="card-actions">
            <button type="submit" className="primary" disabled={busy || !ack || !("change" in checked)}>
              Save
            </button>
            <button type="button" className="outlined" disabled={busy} onClick={() => (setEditing(false), setAck(false), setForm(null))}>
              Cancel
            </button>
          </div>
        </form>
      )}
      <Result result={result} />
    </div>
  );
}
