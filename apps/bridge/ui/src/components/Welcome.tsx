// Welcome to Refab (W-09; ADR-0058; desktop-app.md, "First run"): one
// screen, in place of Home the first time the window opens, and again from
// Home's `Set up`. Everything on it is already done or is one action, and
// nothing is required: `Done` closes it whatever was left. It never
// approves, starts, heats or moves anything. Every act is a person's press
// of its own control; the API key goes from its field straight to Rust.

import { useCallback, useEffect, useRef, useState, type FormEvent } from "react";
import { networkConnection, type AddPrinterRequest, type FoundPrinter, type PrinterRecord } from "@refab/client";
import { errorMessage, type ClaudeStatus, type Phone as PairedPhone, type PhoneAccess } from "../api";
import { useApi, useServer } from "../context";
import { useLive } from "../live";
import { onPress } from "../press";
import { addNetworkPrinter } from "../server";
import { PageHeader, Result } from "../ui";
import { claudeAppLine } from "./ClaudeOnThisPc";
import { AWAY_TICK, PairingQr, PhoneAccessSetup } from "./Phones";
import { LooksRight } from "../pages/AddPrinter";
import { keySavedResult } from "./AssistantSettings";

/** The words this screen shows. */
export const WELCOME_WORDS = {
  title: "Welcome to Refab",
  intro: "Everything here is ready or takes one click. Nothing is required: press Done whenever you like.",
  away: AWAY_TICK,
  awayNote: "Your phone can reach this PC from any network. Nothing else can.",
  noNetwork:
    "This PC is not on a private network, so phones can't reach it yet. Connect it to your home Wi-Fi or router, then open Set up again.",
  wrongNetwork: "Wrong network?",
  plugIn: "Plug a USB printer into this PC and switch it on: it appears here by itself.",
  lookForNetwork: "Look for network printers",
  claudeChecking: "Checking Claude on this PC…",
  claudeOff: "Claude on this PC is off. Turn it on in Phones & agents.",
  keyLabel: "Anthropic API key",
  keyNote: "Optional. Without a key, use Claude on this PC, or add one later in Settings.",
  done: "Done",
  pairAnother: "Pair another phone",
  paired: (name: string) => `Paired ${name}. It can reach Refab now.`,
} as const;

/** How often the printers list is read while the screen is open. */
export const PRINTERS_EVERY_MS = 2000;

/** How often the paired phones are read while the screen is open. */
export const PHONES_EVERY_MS = 2000;

/** A phone that paired since the screen opened (the latest), else `null`. */
function usePairedHere(): PairedPhone | null {
  const api = useApi();
  const live = useLive();
  const refresh = useRef(live.refresh);
  refresh.current = live.refresh;
  const [paired, setPaired] = useState<PairedPhone | null>(null);
  useEffect(() => {
    let stopped = false;
    let known: Set<string> | null = null;
    const load = async () => {
      let list: PairedPhone[];
      try {
        list = await Promise.resolve().then(() => api.phones());
      } catch {
        return;
      }
      if (stopped) return;
      if (!known) {
        known = new Set(list.map((p) => p.phone_id));
        return;
      }
      for (const p of list) {
        if (known.has(p.phone_id)) continue;
        known.add(p.phone_id);
        setPaired(p);
        refresh.current();
      }
    };
    void load();
    const every = setInterval(() => void load(), PHONES_EVERY_MS);
    return () => {
      stopped = true;
      clearInterval(every);
    };
  }, [api]);
  return paired;
}

/** How often Claude on this PC's status is read while the screen is open. */
export const CLAUDE_EVERY_MS = 2000;

function Phone({ access, onChanged }: { access: PhoneAccess | undefined; onChanged: () => void }) {
  const api = useApi();
  const [away, setAway] = useState(true);
  const [choosing, setChoosing] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const paired = usePairedHere();
  const [another, setAnother] = useState<string | null>(null);

  const move = async (ip: string) => {
    setError(null);
    try {
      const change = await api.enablePhoneAccess(ip);
      setMessage(change.message);
      setChoosing(false);
      onChanged();
    } catch (e) {
      setError(errorMessage(e));
    }
  };

  if (!access) return <p className="muted">Checking phone access…</p>;
  if (!access.on) {
    if (access.choices.length === 0) return <p className="note">{WELCOME_WORDS.noNetwork}</p>;
    return <PhoneAccessSetup access={access} onChanged={onChanged} />;
  }
  const host = access.address ? access.address.replace(/:\d+$/, "").replace(/^\[|\]$/g, "") : null;
  const others = access.choices.filter((c) => c !== host);
  // A phone just paired with the code on screen: say so; the code is spent.
  if (paired && another !== paired.phone_id) {
    return (
      <div className="stack">
        <p className="ok" role="status">
          {WELCOME_WORDS.paired(paired.name)}
        </p>
        <button type="button" className="outlined" onClick={() => setAnother(paired.phone_id)}>
          {WELCOME_WORDS.pairAnother}
        </button>
      </div>
    );
  }
  return (
    <div className="stack">
      <p>Scan this code with the Refab app on your phone.</p>
      <PairingQr remote={away} />
      <div className="row">
        <input id="welcome-away" type="checkbox" checked={away} onChange={(e) => setAway(e.target.checked)} />
        <label htmlFor="welcome-away">{WELCOME_WORDS.away}</label>
      </div>
      <p className="muted small">{WELCOME_WORDS.awayNote}</p>
      {host && <p className="note">Phones connect to {host}.</p>}
      {others.length > 0 &&
        (choosing ? (
          <div className="row" aria-label="Other networks">
            {others.map((ip) => (
              <button key={ip} type="button" className="outlined" onClick={onPress(() => void move(ip))}>
                Use {ip}
              </button>
            ))}
            <button type="button" className="link" onClick={() => setChoosing(false)}>
              Keep {host}
            </button>
          </div>
        ) : (
          <button type="button" className="link" onClick={() => setChoosing(true)}>
            {WELCOME_WORDS.wrongNetwork}
          </button>
        ))}
      {message && <p className="note">{message}</p>}
      {error && <p className="error">{error}</p>}
    </div>
  );
}

function AddedPrinter({ printer, onOpenPrinter }: { printer: PrinterRecord; onOpenPrinter?: (printerId: string, edit?: boolean) => void }) {
  const server = useServer();
  const [renaming, setRenaming] = useState(false);
  const [name, setName] = useState(printer.name);
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);
  const save = async (e: FormEvent) => {
    e.preventDefault();
    const next = name.trim();
    if (next.length < 1 || next.length > 64) return;
    setResult(null);
    try {
      await server.renamePrinter(printer.printer_id as never, next);
      setRenaming(false);
    } catch (err) {
      setResult({ ok: false, text: errorMessage(err) });
    }
  };
  return (
    <li className="row">
      {renaming ? (
        <form className="row" onSubmit={onPress((e: FormEvent) => void save(e))}>
          <label htmlFor={`rename-${printer.printer_id}`} className="sr-only">
            New name for {printer.name}
          </label>
          <input id={`rename-${printer.printer_id}`} value={name} maxLength={64} onChange={(e) => setName(e.target.value)} />
          <button type="submit" className="primary">
            Save
          </button>
          <button type="button" className="link" onClick={() => setRenaming(false)}>
            Keep
          </button>
        </form>
      ) : (
        <>
          <span>Added {printer.name}.</span>
          <button
            type="button"
            className="link"
            onClick={() => {
              setName(printer.name);
              setRenaming(true);
            }}
          >
            Rename
          </button>
        </>
      )}
      <LooksRight printerId={printer.printer_id} onOpenPrinter={onOpenPrinter} />
      <Result result={result} />
    </li>
  );
}

function NetworkPrinter({ found, onAdded }: { found: FoundPrinter; onAdded: () => void }) {
  const server = useServer();
  const tray = useApi();
  const [open, setOpen] = useState(false);
  const [name, setName] = useState((found.name ?? found.model ?? found.address ?? "Printer").slice(0, 64));
  const [key, setKey] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const add = async (e: FormEvent) => {
    e.preventDefault();
    if (!found.driver || !found.address) return;
    const typed = key;
    setKey("");
    setBusy(true);
    setError(null);
    try {
      const request: AddPrinterRequest = {
        device_id: found.device_id,
        name: name.trim(),
        driver: found.driver,
        connection: networkConnection(found.address),
        discovery_key: found.discovery_key,
      };
      // The key goes only through the window's own secret command.
      if (typed) await addNetworkPrinter(tray, request, typed);
      else await server.addPrinter(request);
      onAdded();
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setBusy(false);
    }
  };
  const label = found.name ?? found.model ?? found.address ?? "A printer";
  return (
    <li>
      {open ? (
        <form className="row" onSubmit={onPress((e: FormEvent) => void add(e))} aria-label={`Add ${label}`}>
          <label htmlFor={`net-name-${found.discovery_key}`}>Name</label>
          <input id={`net-name-${found.discovery_key}`} value={name} maxLength={64} onChange={(e) => setName(e.target.value)} />
          {found.needs_key && (
            <>
              <label htmlFor={`net-key-${found.discovery_key}`}>Its API key</label>
              <input
                id={`net-key-${found.discovery_key}`}
                type="password"
                autoComplete="off"
                value={key}
                onChange={(e) => setKey(e.target.value)}
              />
            </>
          )}
          <button type="submit" className="primary" disabled={busy || !name.trim() || (found.needs_key === true && !key)}>
            Add
          </button>
          {error && <p className="error">{error}</p>}
        </form>
      ) : (
        <div className="row">
          <span>
            {label} <span className="muted small">{found.address}</span>
          </span>
          <button type="button" className="outlined" onClick={() => setOpen(true)}>
            Add
          </button>
        </div>
      )}
    </li>
  );
}

function Printers({ onOpenPrinter }: { onOpenPrinter?: (printerId: string, edit?: boolean) => void }) {
  const server = useServer();
  const [printers, setPrinters] = useState<PrinterRecord[] | null>(null);
  const [found, setFound] = useState<FoundPrinter[] | null>(null);
  const [looking, setLooking] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(() => {
    server.listPrinters().then(setPrinters, () => {});
  }, [server]);
  useEffect(() => {
    load();
    const every = setInterval(load, PRINTERS_EVERY_MS);
    return () => clearInterval(every);
  }, [load]);

  const look = async () => {
    setLooking(true);
    setError(null);
    try {
      const result = await server.scanPrinters();
      setFound(result.found.filter((f) => f.transport === "network" && !f.added_printer_id && f.checked === true && f.driver && f.address));
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setLooking(false);
    }
  };

  return (
    <div className="stack">
      {printers && printers.length > 0 && (
        <ul className="list" aria-label="Printers added">
          {printers.map((p) => (
            <AddedPrinter key={p.printer_id} printer={p} onOpenPrinter={onOpenPrinter} />
          ))}
        </ul>
      )}
      <p className="note">{WELCOME_WORDS.plugIn}</p>
      <div className="row">
        <button type="button" className="outlined" disabled={looking} onClick={onPress(() => void look())}>
          {WELCOME_WORDS.lookForNetwork}
        </button>
        {looking && <span className="muted">Looking…</span>}
      </div>
      {found && found.length === 0 && <p className="muted">No new network printers found.</p>}
      {found && found.length > 0 && (
        <ul className="list" aria-label="Network printers found">
          {found.map((f) => (
            <NetworkPrinter
              key={`${f.device_id}-${f.discovery_key}`}
              found={f}
              onAdded={() => {
                setFound((l) => (l ?? []).filter((x) => x.discovery_key !== f.discovery_key));
                load();
              }}
            />
          ))}
        </ul>
      )}
      {error && <p className="error">{error}</p>}
    </div>
  );
}

function Claude() {
  const api = useApi();
  const [status, setStatus] = useState<ClaudeStatus | null>(null);
  // Read again while the screen is open: Refab connects the Claude apps
  // just after its server starts, often after this screen first opened.
  useEffect(() => {
    const load = () => {
      api.claudeOnThisPc().then(setStatus, () => {});
    };
    load();
    const every = setInterval(load, CLAUDE_EVERY_MS);
    return () => clearInterval(every);
  }, [api]);
  if (!status || !status.synced) return <p className="muted">{WELCOME_WORDS.claudeChecking}</p>;
  if (!status.on) return <p className="note">{WELCOME_WORDS.claudeOff}</p>;
  return (
    <ul className="list" aria-label="Claude apps">
      {status.apps.map((a, i) => (
        <li key={`${a.app}-${i}`} className={a.outcome === "connected" ? "ok" : "note"}>
          {claudeAppLine(a)}
        </li>
      ))}
    </ul>
  );
}

function ApiKey() {
  const api = useApi();
  const [value, setValue] = useState("");
  const [skipped, setSkipped] = useState(false);
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);
  const save = async (e: FormEvent) => {
    e.preventDefault();
    const typed = value;
    setValue("");
    setResult(null);
    try {
      // W-11: the save checks the connection at once; its outcome shows here.
      setResult(keySavedResult(await api.setModelApiKey(typed)));
    } catch (err) {
      setResult({ ok: false, text: errorMessage(err) });
    }
  };
  if (skipped) return <p className="muted small">Skipped. You can add a key later in Settings.</p>;
  return (
    <form className="stack" onSubmit={onPress((e: FormEvent) => void save(e))}>
      <div className="row">
        <label htmlFor="welcome-api-key">{WELCOME_WORDS.keyLabel}</label>
        <input id="welcome-api-key" type="password" autoComplete="off" value={value} onChange={(e) => setValue(e.target.value)} />
        <button type="submit" className="primary" disabled={!value}>
          Save key
        </button>
        <button type="button" className="link" onClick={() => setSkipped(true)}>
          Skip
        </button>
      </div>
      <p className="muted small">{WELCOME_WORDS.keyNote}</p>
      <Result result={result} />
    </form>
  );
}

export function Welcome({ onDone, onOpenPrinter }: { onDone: () => void; onOpenPrinter?: (printerId: string, edit?: boolean) => void }) {
  const api = useApi();
  const live = useLive();
  const [error, setError] = useState<string | null>(null);
  const finish = async () => {
    setError(null);
    try {
      await api.finishFirstRun();
      onDone();
    } catch (e) {
      setError(errorMessage(e));
    }
  };
  const doneButton = (
    <button type="button" className="primary" onClick={onPress(() => void finish())}>
      {WELCOME_WORDS.done}
    </button>
  );
  return (
    <div aria-label={WELCOME_WORDS.title}>
      <PageHeader title={WELCOME_WORDS.title} actions={doneButton} />
      <p className="muted">{WELCOME_WORDS.intro}</p>
      <section className="card" aria-label="Your phone">
        <h2>Your phone</h2>
        <Phone access={live.status?.phone_access} onChanged={live.refresh} />
      </section>
      <section className="card" aria-label="Printers">
        <h2>Printers</h2>
        <Printers onOpenPrinter={onOpenPrinter} />
      </section>
      <section className="card" aria-label="Claude on this PC">
        <h2>Claude on this PC</h2>
        <Claude />
      </section>
      <section className="card" aria-label="The Refab Assistant">
        <h2>The Refab Assistant</h2>
        <ApiKey />
      </section>
      <div className="row">
        {doneButton}
        {error && <p className="error">{error}</p>}
      </div>
    </div>
  );
}
