// Claude on this PC (W-08; ADR-0057; desktop-app.md, "Claude on this PC"):
// Claude Code and Claude Desktop on this PC use Refab with nothing to set up.
// The switch is the person's own click, through the app's own command
// (`set_claude_on_this_pc`, a press); no window route, card or tool reaches
// it, and no token ever reaches this window.

import { useCallback, useEffect, useState, type ChangeEvent } from "react";
import { errorMessage, type ClaudeAppStatus, type ClaudeStatus } from "../api";
import { useApi } from "../context";
import { onPress } from "../press";

/** The words this card shows. */
export const CLAUDE_WORDS = {
  title: "Claude on this PC",
  switch: "Let Claude on this PC use Refab",
  scopes: "Claude can view, design, prepare and ask to print. Every print still waits for your OK.",
  off: "Off. Claude Code and Claude Desktop do not use Refab unless you set them up below.",
  checking: "Checking Claude Code and Claude Desktop on this PC…",
} as const;

/** How often the status is read again until Refab's start-up sync has run. */
export const CLAUDE_CHECK_EVERY_MS = 1000;

function appName(app: ClaudeAppStatus["app"]): string {
  return app === "claude_code" ? "Claude Code" : "Claude Desktop";
}

/** One Claude app's line, in words. */
export function claudeAppLine(a: ClaudeAppStatus): string {
  const name = appName(a.app);
  switch (a.outcome) {
    case "connected":
      return a.app === "claude_desktop"
        ? `${name}: connected. Restart Claude Desktop to use Refab.`
        : `${name}: connected`;
    case "not_found":
      return `${name}: not found on this PC`;
    case "unparsable":
      return `${name}: its settings file could not be read, so Refab changed nothing. Use Set up below.`;
    case "taken":
      return `${name}: already has another server named "refab", so Refab changed nothing.`;
    case "failed":
      return `${name}: could not be written: ${a.reason ?? "unknown reason"}`;
    case "off":
      return `${name}: not connected`;
  }
}

export function ClaudeOnThisPc() {
  const api = useApi();
  const [status, setStatus] = useState<ClaudeStatus | null>(null);
  const [working, setWorking] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(() => {
    api.claudeOnThisPc().then(setStatus, (e: unknown) => setError(errorMessage(e)));
  }, [api]);
  useEffect(load, [load]);
  // Until Refab's start-up sync has run, the status is not known yet: read
  // it again until it is, with the switch held (no press on a guess).
  const synced = status?.synced === true;
  useEffect(() => {
    if (synced) return;
    const again = setInterval(load, CLAUDE_CHECK_EVERY_MS);
    return () => clearInterval(again);
  }, [synced, load]);

  const change = async (e: ChangeEvent<HTMLInputElement>) => {
    const on = e.target.checked;
    setError(null);
    setWorking(true);
    try {
      setStatus(await api.setClaudeOnThisPc(on));
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setWorking(false);
    }
  };

  const on = status?.on === true;
  const note = !synced ? CLAUDE_WORDS.checking : on ? CLAUDE_WORDS.scopes : CLAUDE_WORDS.off;
  return (
    <section className="card" aria-label={CLAUDE_WORDS.title}>
      <h2>{CLAUDE_WORDS.title}</h2>
      <div className="row">
        <input
          id="claude-on-this-pc"
          type="checkbox"
          role="switch"
          checked={on}
          disabled={!synced || working}
          onChange={onPress((e) => void change(e))}
        />
        <label htmlFor="claude-on-this-pc">{CLAUDE_WORDS.switch}</label>
      </div>
      <p className="note">{note}</p>
      {status && status.apps.length > 0 && (
        <ul className="list" aria-label="Claude apps">
          {status.apps.map((a, i) => (
            <li key={`${a.app}-${i}`} className={a.outcome === "connected" ? "ok" : "note"}>
              {claudeAppLine(a)}
            </li>
          ))}
        </ul>
      )}
      {error && <p className="error">{error}</p>}
    </section>
  );
}
