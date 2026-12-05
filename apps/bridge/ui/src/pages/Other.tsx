// Phones & agents (W-03, with the agents' set-up text from W-04) and
// Settings, grouped as desktop-app.md lists them (W-04). `Placeholder` is
// one line for a page another package builds.

import { useEffect, useState, type ReactNode } from "react";
import { approvalLabel } from "@refab/client";
import { errorMessage, type InstallInfo } from "../api";
import { ComputeTierCardView } from "../assistant/cards/projects";
import type { CardProps } from "../assistant/cards/kit";
import { AgentAccess } from "../components/AgentAccess";
import { AssistantSettings } from "../components/AssistantSettings";
import { ClaudeOnThisPc } from "../components/ClaudeOnThisPc";
import { Grants } from "../components/Grants";
import { Phones } from "../components/Phones";
import { ReachFromAnywhere } from "../components/RemoteLink";
import { ScanEngine } from "../components/ScanEngine";
import { Autostart, LogView } from "../components/Settings";
import { SlicerSettings } from "../components/Slicer";
import { Status as TrayStatusCard } from "../components/Status";
import { Updates } from "../components/Updates";
import { useApi } from "../context";
import { useLive } from "../live";
import { onPress } from "../press";
import { applyTheme, readThemeChoice, saveThemeChoice, type ThemeChoice } from "../theme";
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

/** Close the window: keep Refab running in the tray, or quit (asks while a printer is active). */
function KeepRunning() {
  const api = useApi();
  const [on, setOn] = useState<boolean | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    api.windowSettings().then(
      (s) => setOn(s.keep_running_when_closed),
      (e: unknown) => setError(errorMessage(e)),
    );
  }, [api]);
  const change = async (wanted: boolean) => {
    setError(null);
    try {
      setOn((await api.setKeepRunning(wanted)).keep_running_when_closed);
    } catch (e) {
      setError(errorMessage(e));
    }
  };
  return (
    <div className="row">
      <input
        id="keep-running"
        type="checkbox"
        checked={on ?? true}
        disabled={on === null}
        onChange={onPress((e) => void change(e.target.checked))}
      />
      <label htmlFor="keep-running">Keep Refab running when the window is closed</label>
      {error && <span className="error">{error}</span>}
    </div>
  );
}

function ThemePicker() {
  const [choice, setChoice] = useState<ThemeChoice>(readThemeChoice);
  const pick = (c: ThemeChoice) => {
    setChoice(c);
    saveThemeChoice(c);
    applyTheme(c);
  };
  return (
    <fieldset className="segmented">
      <legend>Appearance</legend>
      {(
        [
          ["system", "Like Windows"],
          ["light", "Light"],
          ["dark", "Dark"],
        ] as const
      ).map(([value, label]) => (
        <label key={value} className={choice === value ? "on" : undefined}>
          <input type="radio" name="theme" value={value} checked={choice === value} onChange={() => pick(value)} />
          {label}
        </label>
      ))}
    </fieldset>
  );
}

/** Settings' groups, in the order of the list on the left (desktop-app.md, "Settings"). */
export const SETTINGS_GROUPS = [
  { id: "general", label: "General" },
  { id: "assistant", label: "Assistant" },
  { id: "printers", label: "Printers & safety" },
  { id: "connections", label: "Phones & agents" },
  { id: "slicer", label: "Slicer" },
  { id: "scanning", label: "Scanning" },
  { id: "updates", label: "Updates" },
  { id: "data", label: "Data" },
  { id: "diagnostics", label: "Diagnostics" },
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

/** The words of the USB auto-add switch (W-09). */
export const AUTO_ADD_USB = "Add USB printers when they are plugged in";

/**
 * `Add USB printers when they are plugged in` (W-09; `printers.auto_add_usb`):
 * the tray's own switch, `GET`/`PUT /v1/printers/auto-add-usb` (tray only on
 * the server; the `PUT` is a press).
 */
export function AutoAddUsb() {
  const tray = useApi();
  const [on, setOn] = useState<boolean | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    tray.api({ method: "GET", path: "/v1/printers/auto-add-usb" }).then(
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
      const a = await tray.api({ method: "PUT", path: "/v1/printers/auto-add-usb", body: JSON.stringify({ enabled: next }) });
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
          id="auto-add-usb"
          type="checkbox"
          role="switch"
          checked={on === true}
          disabled={on === null}
          onChange={onPress((e) => void change(e.target.checked))}
        />
        <label htmlFor="auto-add-usb">{AUTO_ADD_USB}</label>
      </div>
      <p className="muted small">Refab adds a USB printer it finds, reading only what it is. It never moves, heats or prints without you.</p>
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
        <AutoAddUsb />
        <p className="muted">No printers yet.</p>
      </>
    );
  return (
    <>
    <AutoAddUsb />
    <table className="table" aria-label="Printers & safety">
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

function DataGroup({ info }: { info: InstallInfo | null }) {
  const tray = useApi();
  const live = useLive();
  const [asking, setAsking] = useState(false);
  const { busy, result, run } = useOutcome();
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
      <p className="muted small">A back-up holds the database and every file: projects, models, photos and G-code. Keys and tokens are never in it.</p>
      <div className="row">
        <button
          type="button"
          className="outlined"
          disabled={busy}
          onClick={onPress(() =>
            void run(async () => {
              const bytes = await tray.backUp();
              return bytes === null ? null : `Backed up (${(bytes / 1_048_576).toFixed(1)} MB).`;
            }),
          )}
        >
          Back up now
        </button>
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

function Diagnostics() {
  const tray = useApi();
  const live = useLive();
  const { busy, result, run } = useOutcome();
  const anyBusy = live.rows.some((r) => !["idle", "offline", undefined].includes(r.state?.kind));
  return (
    <div className="stack">
      <TrayStatusCard status={live.status} onChanged={live.refresh} />
      <div className="row">
        <button
          type="button"
          className="outlined"
          disabled={busy || anyBusy}
          title={anyBusy ? "Not while a printer is busy" : undefined}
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
  const [group, setGroup] = useState<SettingsGroup>(start ?? "general");
  const [info, setInfo] = useState<InstallInfo | null>(null);
  useEffect(() => {
    tray.installInfo().then(setInfo, () => setInfo(null));
  }, [tray]);
  const needsServer = (body: ReactNode) => (up ? body : <p className="muted">This shows once the Refab server on this PC is running.</p>);
  const body = ((): ReactNode => {
    switch (group) {
      case "general":
        return (
          <>
            <Autostart />
            <KeepRunning />
            <ThemePicker />
          </>
        );
      case "assistant":
        return needsServer(<AssistantSettings onSetUpAgent={onGo ? () => onGo("connections") : undefined} />);
      case "printers":
        return needsServer(<PrintersAndSafety onOpenPrinter={onOpenPrinter} />);
      case "connections":
        return (
          <p>
            Pairing phones and agents' tokens are on their own page.{" "}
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
      case "diagnostics":
        return <Diagnostics />;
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
