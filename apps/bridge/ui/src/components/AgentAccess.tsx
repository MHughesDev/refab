// Agent access (W-10; ADR-0059; desktop-app.md, "Agent access"): one choice
// for every agent, Limited or Full. A read of `GET /v1/agents/access` when
// the page opens; a change is the press of the other option's own button,
// sent as `PUT /v1/agents/access` through the window's `api` (a human-only
// route on the server). Until the server answers, the old value stays; no
// agent, card or tool reaches it.

import { useEffect, useState } from "react";
import { errorMessage, errorOfAnswer } from "../api";
import { useApi } from "../context";
import { onPress } from "../press";

export type AccessLevel = "limited" | "full";

/** The words this card shows, exactly as desktop-app.md gives them. */
export const ACCESS_WORDS = {
  title: "Agent access",
  limited: "Limited",
  full: "Full",
  limitedLine: "Agents can look, design and prepare prints.",
  fullLine: "Agents can also ask to print and control printers. You still approve every print.",
} as const;

const OPTIONS: Array<{ level: AccessLevel; label: string }> = [
  { level: "limited", label: ACCESS_WORDS.limited },
  { level: "full", label: ACCESS_WORDS.full },
];

function levelOf(body: string): AccessLevel | null {
  try {
    const access = (JSON.parse(body) as { access?: unknown }).access;
    return access === "limited" || access === "full" ? access : null;
  } catch {
    return null;
  }
}

export function AgentAccess() {
  const tray = useApi();
  const [level, setLevel] = useState<AccessLevel | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    tray.api({ method: "GET", path: "/v1/agents/access" }).then(
      (a) => {
        if (a.status === 200) setLevel(levelOf(a.body));
        else setError(errorOfAnswer(a).message);
      },
      (e: unknown) => setError(errorMessage(e)),
    );
  }, [tray]);

  const choose = async (next: AccessLevel) => {
    setError(null);
    setBusy(true);
    try {
      const a = await tray.api({ method: "PUT", path: "/v1/agents/access", body: JSON.stringify({ access: next }) });
      if (a.status !== 200) throw errorOfAnswer(a);
      const now = levelOf(a.body);
      if (now) setLevel(now);
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <section className="card" aria-label={ACCESS_WORDS.title}>
      <h2>{ACCESS_WORDS.title}</h2>
      <div className="segmented" role="group" aria-label={ACCESS_WORDS.title}>
        {OPTIONS.map((o) => (
          <button
            key={o.level}
            type="button"
            aria-pressed={level === o.level}
            className={level === o.level ? "on" : undefined}
            disabled={level === null || busy || level === o.level}
            onClick={onPress(() => void choose(o.level))}
          >
            {o.label}
          </button>
        ))}
      </div>
      {level && <p className="note">{level === "limited" ? ACCESS_WORDS.limitedLine : ACCESS_WORDS.fullLine}</p>}
      {error && <p className="error">{error}</p>}
    </section>
  );
}
