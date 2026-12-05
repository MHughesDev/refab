import { useCallback, useState, type FormEvent } from "react";
import { errorMessage } from "../api";
import { useApi } from "../context";
import { onPress } from "../press";
import { NO_KEY_WORDS, keySavedResult } from "./AssistantSettings";

// W-11 (ADR-0060 item 9): `Start with Windows` and `Keep running` (both
// always on; Quit is in the tray menu) and the unused `KillSwitch` are gone
// from here. The red `Stop everything` in the sidebar is unchanged.

/**
 * The Assistant page's no-key state (W-06; W-11, ADR-0060 item 8): calm
 * words, not an error, and the key's password field. `Save key` saves the
 * key and checks the connection in the same press; the field is cleared and
 * the key never shown again.
 */
export function ModelApiKey({ onSetUpAgent }: { onSetUpAgent?: () => void } = {}) {
  const api = useApi();
  const [key, setKey] = useState("");
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);
  const save = async (e: FormEvent) => {
    e.preventDefault();
    const value = key;
    setKey("");
    setResult(null);
    try {
      setResult(keySavedResult(await api.setModelApiKey(value)));
    } catch (err) {
      setResult({ ok: false, text: errorMessage(err) });
    }
  };
  return (
    <section className="card" aria-label="Assistant">
      <h2>{NO_KEY_WORDS.title}</h2>
      <p className="muted small">{NO_KEY_WORDS.line}</p>
      <form className="row" onSubmit={onPress(save)}>
        <label htmlFor="model-api-key">Anthropic API key</label>
        <input
          id="model-api-key"
          type="password"
          autoComplete="off"
          spellCheck={false}
          value={key}
          onChange={(e) => setKey(e.target.value)}
        />
        <button type="submit" disabled={!key.trim()}>
          Save key
        </button>
        {onSetUpAgent && (
          <button type="button" className="outlined" onClick={onSetUpAgent}>
            Set up an agent
          </button>
        )}
      </form>
      {result && <p className={result.ok ? "ok" : "note"}>{result.text}</p>}
    </section>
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
