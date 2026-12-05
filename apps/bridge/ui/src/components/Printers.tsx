import { useEffect, useState, type FormEvent } from "react";
import { errorMessage, type PrinterRow } from "../api";
import { useApi } from "../context";
import { onPress } from "../press";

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
    <form className="row" onSubmit={onPress(save)}>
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
 * The local "Allow auto-approve" tick (ADR-0023, ADR-0047). It starts off
 * and changes only on a click (the press goes with the command, checked
 * again in Rust). Unticking it makes every start ask; it does not end the
 * acknowledgment.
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
        onChange={onPress((e) => void change(e.target.checked))}
      />
      <label htmlFor={id}>Allow auto-approve</label>
      {!available && <span className="note">comes in M2</span>}
      {available && <span className="muted small">Lets this printer start prints on its own when auto-approve is on.</span>}
      {error && <span className="error">{error}</span>}
    </div>
  );
}

/**
 * Stop Printer: the tray's own stop, through the bridge's gate, server or
 * not. One click, red, never behind a shortcut.
 */
export function StopButton({ printerId, label = "Stop Printer", name }: { printerId: string; label?: string; name?: string }) {
  const api = useApi();
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);
  const stop = async () => {
    setBusy(true);
    setResult(null);
    try {
      const r = await api.stopPrinter(printerId);
      setResult({ ok: r.accepted, text: r.accepted && name ? `${name} stopped` : r.detail });
    } catch (e) {
      setResult({ ok: false, text: errorMessage(e) });
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="row">
      <button
        type="button"
        className="danger"
        onClick={onPress(stop)}
        disabled={busy}
        aria-label={name && label !== "Stop Printer" ? `${label} ${name}` : undefined}
      >
        {label}
      </button>
      {result && (
        <span className={result.ok ? "ok" : "error"} role="status">
          {result.text}
        </span>
      )}
    </div>
  );
}
