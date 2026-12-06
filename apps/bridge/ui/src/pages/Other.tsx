// Phones & agents (W-03, with the agents' set-up text from W-04) and
// Settings, grouped as desktop-app.md lists them (W-04; from W-11, ADR-0060
// item 9, exactly: Agent access, Assistant, Printers, Phones, Slicer,
// Scanning, Updates, Data, About). `Placeholder` is one line for a page
// another package builds.

import { useEffect, useState, type ReactNode } from "react";
import { approvalLabel } from "@refab/client";
import { errorMessage, type InstallInfo, type Upkeep } from "../api";
import { ComputeTierCardView } from "../assistant/cards/projects";
import type { CardProps } from "../assistant/cards/kit";
import { AgentAccess } from "../components/AgentAccess";
import { AssistantSettings } from "../components/AssistantSettings";
import { ClaudeOnThisPc } from "../components/ClaudeOnThisPc";
import { Grants } from "../components/Grants";
import { Phones } from "../components/Phones";
import { ReachFromAnywhere } from "../components/RemoteLink";
import { ScanEngine } from "../components/ScanEngine";
import { LogView } from "../components/Settings";
import { SlicerSettings } from "../components/Slicer";
import { Status as TrayStatusCard } from "../components/Status";
import { Updates } from "../components/Updates";
import { useApi } from "../context";
import { useLive } from "../live";
import { onPress } from "../press";
import { PageHeader, Result } from "../ui";

export function Placeholder({ title, line }: { title: string; line: string }) {
  return (
    <>
      <PageHeader title={title} />
      <div className="card empty">
        <p>{line}</p>
      </div>
    </>
  );
}

export function ConnectionsPage() {
  const live = useLive();
  const up = live.status?.server.state === "running";
  return (
    <>
      <PageHeader title="Phones & agents" />
      {!up && <p className="muted">These show once the Refab server on this PC is running.</p>}
      {up && live.status && (
        <Phones access={live.status.phone_access} firewall={live.status.firewall} onChanged={live.refresh} />
      )}
      {up && <ReachFromAnywhere />}
      {up && <AgentAccess />}
      {up && <ClaudeOnThisPc />}
      {up && <Grants />}
    </>
  );
}

/** Settings' groups, in the order of the list on the left (desktop-app.md, "Settings"). */
export const SETTINGS_GROUPS = [
  { id: "agent-access", label: "Agent access" },
  { id: "assistant", label: "Assistant" },
  { id: "printers", label: "Printers" },
  { id: "phones", label: "Phones" },
  { id: "slicer", label: "Slicer" },
  { id: "scanning", label: "Scanning" },
  { id: "updates", label: "Updates" },
  { id: "data", label: "Data" },
  { id: "about", label: "About" },
] as const;

export type SettingsGroup = (typeof SETTINGS_GROUPS)[number]["id"];

/** One press-backed action with its outcome line. */
function useOutcome() {
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);
  const run = async (call: () => Promise<string | null>) => {
    setBusy(true);
    setResult(null);
    try {
      const text = await call();
      if (text) setResult({ ok: true, text });
    } catch (e) {
      setResult({ ok: false, text: errorMessage(e) });
    } finally {
      setBusy(false);
    }
  };
  return { busy, result, run };
}

/** The words of the auto-add switch (W-09; W-11 for network printers too). */
export const AUTO_ADD = "Add printers when they are found";

/**
 * `Add printers when they are found` (W-09, W-11; `printers.auto_add`): the
 * tray's own switch, `GET`/`PUT /v1/printers/auto-add` (tray only on the
 * server; the `PUT` is a press). A printer added by itself is only read:
 * it never moves, heats or prints, and its limits wait for `Looks right`.
 */
export function AutoAdd() {
  const tray = useApi();
  const [on, setOn] = useState<boolean | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    tray.api({ method: "GET", path: "/v1/printers/auto-add" }).then(
      (a) => {
        try {
          if (a.status === 200) setOn((JSON.parse(a.body) as { enabled: boolean }).enabled);
        } catch {
          setOn(null);
        }
      },
      () => setOn(null),
    );
  }, [tray]);
  const change = async (next: boolean) => {
    setError(null);
    try {
      const a = await tray.api({ method: "PUT", path: "/v1/printers/auto-add", body: JSON.stringify({ enabled: next }) });
      if (a.status !== 200) throw new Error("That did not go through. Try again.");
      setOn((JSON.parse(a.body) as { enabled: boolean }).enabled);
    } catch (e) {
      setError(e instanceof Error ? e.message : errorMessage(e));
    }
  };
  return (
    <div className="stack">
      <div className="row">
        <input
          id="auto-add"
          type="checkbox"
          role="switch"
          checked={on === true}
          disabled={on === null}
          onChange={onPress((e) => void change(e.target.checked))}
        />
        <label htmlFor="auto-add">{AUTO_ADD}</label>
      </div>
      <p className="muted small">
        Refab adds a USB printer it finds, and a network printer that needs no key, reading only what it is. It never moves, heats or prints without you, and
        each waits for your Looks right on its limits.
      </p>
      {error && <p className="error">{error}</p>}
    </div>
  );
}

function PrintersAndSafety({ onOpenPrinter }: { onOpenPrinter?: (printerId: string) => void }) {
  const live = useLive();
  const items = live.frame?.items ?? [];
  if (items.length === 0)
    return (
      <>
        <AutoAdd />
        <p className="muted">No printers yet.</p>
      </>
    );
  return (
    <>
    <AutoAdd />
    <table className="table" aria-label="Printers">
      <tbody>
        {items.map((p) => (
          <tr key={p.printerId}>
            <th scope="row">{p.name}</th>
            <td>{approvalLabel(p.approvalMode, p.pcAllowsAutoApprove)}</td>
            <td className="right">
              {onOpenPrinter && (
                <button type="button" className="link" onClick={() => onOpenPrinter(p.printerId)}>
                  Approval and limits
                </button>
              )}
            </td>
          </tr>
        ))}
      </tbody>
    </table>
    </>
  );
}

/** `today 03:12`, `yesterday 03:12`, or the date and time. */
export function backupWhen(at: Date, now: Date): string {
  const time = at.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  const day = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  const days = Math.round((day(now) - day(at)) / 86_400_000);
  if (days === 0) return `today ${time}`;
  if (days === 1) return `yesterday ${time}`;
  return `${at.toLocaleDateString()} ${time}`;
}

/** Settings › Data's back-up line (W-11, ADR-0060 item 2). */
export function backupLine(upkeep: Upkeep, now: Date = new Date()): string {
  const b = upkeep.backups;
  if (!b.auto) return b.last_at ? `Daily back-ups are off. Last: ${backupWhen(new Date(b.last_at), now)}.` : "Daily back-ups are off.";
  if (!b.last_at) return "Backed up every day. Not backed up yet.";
  return `Backed up every day. Last: ${backupWhen(new Date(b.last_at), now)}. The last ${b.kept} are kept in the backups folder.`;
}

function DataGroup({ info }: { info: InstallInfo | null }) {
  const tray = useApi();
  const live = useLive();
  const [asking, setAsking] = useState(false);
  const [upkeep, setUpkeep] = useState<Upkeep | null>(null);
  const { busy, result, run } = useOutcome();
  useEffect(() => {
    tray.api({ method: "GET", path: "/v1/upkeep" }).then(
      (a) => {
        try {
          const u = a.status === 200 ? (JSON.parse(a.body) as Partial<Upkeep>) : null;
          setUpkeep(u?.backups ? (u as Upkeep) : null);
        } catch {
          setUpkeep(null);
        }
      },
      () => setUpkeep(null),
    );
  }, [tray]);
  const anyBusy = live.rows.some((r) => !["idle", "offline", undefined].includes(r.state?.kind));
  return (
    <div className="stack">
      <div className="row">
        <span>Data folder</span>
        <span className="muted">{info?.data_dir ?? ""}</span>
        <button type="button" className="outlined" onClick={onPress(() => void run(async () => (await tray.openDataFolder(), null)))}>
          Open folder
        </button>
      </div>
      {upkeep && <p data-testid="backup-line">{backupLine(upkeep)}</p>}
      <p className="muted small">A back-up holds the database and every file: projects, models, photos and G-code. Keys and tokens are never in it.</p>
      <div className="row">
        {asking ? (
          <>
            <span>Restore a back-up? Everything here is replaced by it; the data now is kept aside in the data folder.</span>
            <button
              type="button"
              className="danger"
              disabled={busy}
              onClick={onPress(() =>
                void run(async () => {
                  setAsking(false);
                  const staged = await tray.restoreBackup();
                  return staged === null ? null : `Restoring ${staged.files} files. Refab restarts its server; this window comes back when it is done.`;
                }),
              )}
            >
              Restore…
            </button>
            <button type="button" onClick={() => setAsking(false)}>
              Keep what is here
            </button>
          </>
        ) : (
          <button type="button" className="outlined" disabled={busy || anyBusy} title={anyBusy ? "Only with every printer idle" : undefined} onClick={() => setAsking(true)}>
            Restore…
          </button>
        )}
      </div>
      {anyBusy && <p className="muted small">Restore works only with every printer idle.</p>}
      <Result result={result} />
    </div>
  );
}

/** About's server and bridge state, `Restart server`, the support bundle and the log (the old Diagnostics group). */
function Diagnostics() {
  const tray = useApi();
  const live = useLive();
  const { busy, result, run } = useOutcome();
  // The same rule as Rust's (`restart_server`) and Quit: only an active
  // printer (a job, printing, paused, preparing or a heater on) waits; one
  // that is offline or in an error never greys it out.
  const anyActive = live.frame?.items.some((i) => i.active) ?? false;
  return (
    <div className="stack">
      <TrayStatusCard status={live.status} onChanged={live.refresh} />
      <div className="row">
        <button
          type="button"
          className="outlined"
          disabled={busy || anyActive}
          title={anyActive ? "Not while a printer is printing or heating" : undefined}
          onClick={onPress(() => void run(async () => (await tray.restartServer(), "Restarting the server.")))}
        >
          Restart server
        </button>
        <button
          type="button"
          className="outlined"
          disabled={busy}
          onClick={onPress(() => void run(async () => ((await tray.saveSupportBundle()) === null ? null : "Saved. It holds the logs and versions, and no keys or tokens.")))}
        >
          Save support bundle…
        </button>
      </div>
      <Result result={result} />
      <LogView />
    </div>
  );
}

/** Settings › About's `Open-source licences` (P1-23): the install's
 * THIRD-PARTY-NOTICES.txt, read once from the tray and shown read-only. */
function Licences() {
  const tray = useApi();
  const [open, setOpen] = useState(false);
  const [text, setText] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const show = () => {
    setOpen(true);
    if (text === null && error === null) {
      tray.thirdPartyNotices().then(
        (n) => setText(n.text),
        (e) => setError(errorMessage(e)),
      );
    }
  };
  return (
    <>
      <p>
        THIRD-PARTY-NOTICES.txt, in the folder Refab is installed in.{" "}
        <button type="button" className="link" aria-expanded={open} onClick={open ? () => setOpen(false) : show}>
          {open ? "Hide" : "Show"}
        </button>
      </p>
      {open && error !== null && <p className="muted">{error}</p>}
      {open && error === null && text === null && <p className="muted">Loading…</p>}
      {open && text !== null && (
        <pre className="log" aria-label="Open-source licences" tabIndex={0}>
          {text}
        </pre>
      )}
    </>
  );
}

/** Where the privacy policy lives: docs/privacy.md on GitHub. The window
 * cannot open a browser yet, so it is shown as text. */
export const PRIVACY_POLICY_URL = "https://github.com/MHughesDev/refab/blob/main/docs/privacy.md";

/**
 * Settings › About's `Save diagnostics…` (M4-01; desktop-app.md, "Save
 * diagnostics"): a press, then Rust's save dialog; the file holds versions,
 * states and the last log lines with every key, name and address removed.
 */
function SaveDiagnostics() {
  const tray = useApi();
  const { busy, result, run } = useOutcome();
  return (
    <>
      <p className="muted small">
        One file to send with a bug report: versions, the state of the server, the bridge and the printers, and the last lines of the logs. Keys, tokens,
        names, file names, addresses and your Windows user name are taken out. Refab sends it nowhere: you choose where to save it and who to give it to.
      </p>
      <div className="row">
        <button
          type="button"
          className="outlined"
          disabled={busy}
          onClick={onPress(() => void run(async () => ((await tray.saveDiagnostics()) === null ? null : "Saved. Attach the file to your bug report.")))}
        >
          Save diagnostics…
        </button>
      </div>
      <Result result={result} />
    </>
  );
}

export function SettingsPage({ onGo, onOpenPrinter, start }: { onGo?: (page: "connections") => void; onOpenPrinter?: (printerId: string) => void; start?: SettingsGroup }) {
  const tray = useApi();
  const live = useLive();
  const up = live.status?.server.state === "running";
  const [group, setGroup] = useState<SettingsGroup>(start ?? "agent-access");
  const [info, setInfo] = useState<InstallInfo | null>(null);
  useEffect(() => {
    tray.installInfo().then(setInfo, () => setInfo(null));
  }, [tray]);
  const needsServer = (body: ReactNode) => (up ? body : <p className="muted">This shows once the Refab server on this PC is running.</p>);
  const body = ((): ReactNode => {
    switch (group) {
      case "agent-access":
        return (
          <p>
            Which agents may use Refab, and the switch for agent access, are on Phones & agents.{" "}
            {onGo && (
              <button type="button" className="link" onClick={() => onGo("connections")}>
                Open Phones & agents
              </button>
            )}
          </p>
        );
      case "assistant":
        return needsServer(<AssistantSettings onSetUpAgent={onGo ? () => onGo("connections") : undefined} />);
      case "printers":
        return needsServer(<PrintersAndSafety onOpenPrinter={onOpenPrinter} />);
      case "phones":
        return (
          <p>
            Pairing a phone, and each phone's Away from home, are on Phones & agents.{" "}
            {onGo && (
              <button type="button" className="link" onClick={() => onGo("connections")}>
                Open Phones & agents
              </button>
            )}
          </p>
        );
      case "slicer":
        return needsServer(<SlicerSettings />);
      case "scanning":
        return (
          <>
            {needsServer(<ComputeTierCardView {...({} as CardProps)} />)}
            <ScanEngine />
          </>
        );
      case "updates":
        return <Updates />;
      case "data":
        return needsServer(<DataGroup info={info} />);
      case "about":
        return (
          <dl className="facts">
            <dt>Version</dt>
            <dd>{info?.version ?? live.status?.version ?? ""}</dd>
            <dt>Licence</dt>
            <dd>Open source (MIT)</dd>
            <dt>View on GitHub</dt>
            <dd>github.com/MHughesDev/refab</dd>
            <dt>Open-source licences</dt>
            <dd>
              <Licences />
            </dd>
            <dt>Privacy policy</dt>
            <dd>{PRIVACY_POLICY_URL}</dd>
            <dt>Diagnostics</dt>
            <dd>
              <SaveDiagnostics />
            </dd>
            <dt>Server and bridge</dt>
            <dd>
              <Diagnostics />
            </dd>
          </dl>
        );
    }
  })();
  return (
    <>
      <PageHeader title="Settings" />
      <div className="two-col">
        <nav aria-label="Settings groups">
          <ul className="list">
            {SETTINGS_GROUPS.map((g) => (
              <li key={g.id}>
                <button type="button" className={`nav-item${group === g.id ? " on" : ""}`} aria-current={group === g.id ? "page" : undefined} onClick={() => setGroup(g.id)}>
                  {g.label}
                </button>
              </li>
            ))}
          </ul>
        </nav>
        <section className="card" aria-label={SETTINGS_GROUPS.find((g) => g.id === group)?.label}>
          <h2>{SETTINGS_GROUPS.find((g) => g.id === group)?.label}</h2>
          {body}
        </section>
      </div>
    </>
  );
}
