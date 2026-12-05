import { useCallback, useEffect, useState, type FormEvent } from "react";
import { errorCode, errorMessage } from "../api";
import { useApi } from "../context";
import { onPress } from "../press";

/**
 * The Anthropic model API key, as the Assistant page asks for it when it is
 * missing (W-06). A password field, cleared once sent; the key goes to the
 * server's encrypted store and is never shown again. Settings › Assistant
 * has the full form.
 */
export function ModelApiKey() {
  const api = useApi();
  const [key, setKey] = useState("");
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);
  const save = async (e: FormEvent) => {
    e.preventDefault();
    const value = key;
    setKey("");
    setResult(null);
    try {
      await api.setModelApiKey(value);
      setResult({ ok: true, text: "Saved. The key is stored encrypted on this PC." });
    } catch (err) {
      setResult({ ok: false, text: errorMessage(err) });
    }
  };
  return (
    <section className="card" aria-label="Assistant">
      <h2>Refab Assistant</h2>
      <form className="row" onSubmit={onPress(save)}>
        <label htmlFor="model-api-key">Model API key</label>
        <input
          id="model-api-key"
          type="password"
          autoComplete="off"
          spellCheck={false}
          value={key}
          onChange={(e) => setKey(e.target.value)}
        />
        <button type="submit" disabled={!key.trim()}>
          Save
        </button>
      </form>
      {result && <p className={result.ok ? "ok" : "error"}>{result.text}</p>}
    </section>
  );
}

/** The kill switch. Not active before M1-10: the window says so plainly. */
export function KillSwitch() {
  const api = useApi();
  const [confirming, setConfirming] = useState(false);
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);
  const engage = async () => {
    setConfirming(false);
    try {
      await api.killSwitch();
      setResult({ ok: true, text: "Kill switch engaged: every agent is stopped." });
    } catch (e) {
      const text = errorMessage(e);
      setResult({
        ok: false,
        text: errorCode(e) === "not_implemented" ? text : `The kill switch failed: ${text}`,
      });
    }
  };
  return (
    <section className="card" aria-label="Kill switch">
      <h2>Kill switch</h2>
      <p className="note">Stops every agent at once. It is not active yet: it arrives with work package M1-10.</p>
      {confirming ? (
        <div className="row">
          <button type="button" className="danger" onClick={onPress(() => void engage())}>
            Engage the kill switch
          </button>
          <button type="button" onClick={() => setConfirming(false)}>
            Cancel
          </button>
        </div>
      ) : (
        <button type="button" className="danger" onClick={() => setConfirming(true)}>
          Kill switch…
        </button>
      )}
      {result && <p className={result.ok ? "ok" : "error"}>{result.text}</p>}
    </section>
  );
}

/** Start with Windows. */
export function Autostart() {
  const api = useApi();
  const [autostart, setAutostart] = useState<boolean | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    api.autostartEnabled().then(setAutostart, (e: unknown) => setError(errorMessage(e)));
  }, [api]);

  const change = async (on: boolean) => {
    setError(null);
    try {
      setAutostart(await api.setAutostart(on));
    } catch (e) {
      setError(errorMessage(e));
    }
  };

  return (
    <div className="row">
      <input
        id="autostart"
        type="checkbox"
        checked={autostart ?? false}
        disabled={autostart === null}
        onChange={onPress((e) => void change(e.target.checked))}
      />
      <label htmlFor="autostart">Start Refab with Windows</label>
      {error && <span className="error">{error}</span>}
    </div>
  );
}

/** The log file's last lines, with secrets already removed by Rust. */
export function LogView() {
  const api = useApi();
  const [lines, setLines] = useState<string[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const loadLogs = useCallback(async () => {
    try {
      setLines(await api.logs(200));
    } catch (e) {
      setError(errorMessage(e));
    }
  }, [api]);
  return (
    <div className="stack">
      <button type="button" className="outlined" onClick={() => void loadLogs()}>
        {lines ? "Refresh the log" : "Show the log"}
      </button>
      {lines && <pre className="log">{lines.join("\n")}</pre>}
      {error && <p className="error">{error}</p>}
    </div>
  );
}
