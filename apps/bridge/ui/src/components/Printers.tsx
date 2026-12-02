import { useEffect, useState, type FormEvent } from "react";
import { errorMessage, type PrinterRow } from "../api";
import { useApi } from "../context";

/**
 * A printer's access code, typed on the PC. A password field: the code is
 * never shown, and once sent it is cleared from the field and from this
 * component's state. It goes to one place only, the tray's
 * `set_access_code` command (the bridge core's DPAPI store), never to the
 * server and never to a log.
 */
export function AccessCodeField({ printerId }: { printerId: string }) {
  const api = useApi();
  const [code, setCode] = useState("");
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);
  const save = async (e: FormEvent) => {
    e.preventDefault();
    if (!code) return;
    const value = code;
    setCode("");
    setBusy(true);
    setResult(null);
    try {
      await api.setAccessCode(printerId, value);
      setResult({ ok: true, text: "Access code saved on this PC." });
    } catch (err) {
      setResult({ ok: false, text: errorMessage(err) });
    } finally {
      setBusy(false);
    }
  };
  const id = `access-code-${printerId}`;
  return (
    <form className="row" onSubmit={save}>
      <label htmlFor={id}>Access code</label>
      <input
        id={id}
        type="password"
        autoComplete="off"
        spellCheck={false}
        value={code}
        onChange={(e) => setCode(e.target.value)}
        maxLength={256}
      />
      <button type="submit" disabled={busy || code.length === 0}>
        Save
      </button>
      {result && <span className={result.ok ? "ok" : "error"}>{result.text}</span>}
    </form>
  );
}

/**
 * The local "Allow auto-approve" tick (ADR-0023). It starts off, changes
 * only on a click, and until M2 it is greyed and cannot be turned on.
 */
export function AutoApproveBox({ printer }: { printer: PrinterRow }) {
  const api = useApi();
  const [on, setOn] = useState(printer.allow_auto_approve);
  useEffect(() => setOn(printer.allow_auto_approve), [printer.allow_auto_approve]);
  const [error, setError] = useState<string | null>(null);
  const available = printer.auto_approve_available;
  const id = `auto-approve-${printer.printer_id}`;
  const change = async (wanted: boolean) => {
    setError(null);
    try {
      setOn(await api.setAllowAutoApprove(printer.printer_id, wanted));
    } catch (e) {
      setError(errorMessage(e));
    }
  };
  return (
    <div className="row">
      <input
        id={id}
        type="checkbox"
        checked={on}
        disabled={!available}
        onChange={(e) => void change(e.target.checked)}
      />
      <label htmlFor={id}>Allow auto-approve</label>
      {!available && <span className="note">comes in M2</span>}
      {error && <span className="error">{error}</span>}
    </div>
  );
}

/** Stop Printer: through the bridge's own gate, server or not. */
export function StopButton({ printerId }: { printerId: string }) {
  const api = useApi();
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);
  const stop = async () => {
    setBusy(true);
    setResult(null);
    try {
      const r = await api.stopPrinter(printerId);
      setResult({ ok: r.accepted, text: r.detail });
    } catch (e) {
      setResult({ ok: false, text: errorMessage(e) });
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="row">
      <button type="button" className="danger" onClick={stop} disabled={busy}>
        Stop Printer
      </button>
      {result && <span className={result.ok ? "ok" : "error"}>{result.text}</span>}
    </div>
  );
}

export function Printers({ printers }: { printers: PrinterRow[] }) {
  return (
    <section className="card" aria-label="Printers">
      <h2>Printers</h2>
      {printers.length === 0 && <p className="note">No printers on this bridge yet. Add one from the phone app.</p>}
      <ul className="list">
        {printers.map((p) => (
          <li key={p.printer_id} className="printer">
            <div className="row">
              <strong>{p.name}</strong>
              <span className="note">{p.state?.kind ?? "unknown"}</span>
              {p.job_id && <span className="note">job {p.job_id}</span>}
            </div>
            <StopButton printerId={p.printer_id} />
            <AccessCodeField printerId={p.printer_id} />
            <AutoApproveBox printer={p} />
          </li>
        ))}
      </ul>
    </section>
  );
}
