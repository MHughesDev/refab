// `Allowed macros` on a printer's page (G-09; desktop-app.md, "A printer";
// configuration.md, `safety.allowed_macros`): the Klipper macros a person
// allows, each shown upper case, with `Remove`, a field and `Add`. Adding and
// removing only change the list on screen; `Save macros` is the person's own click
// and sends the whole list as one settings change through the window's press,
// against the settings' `base_version`. An agent can never set this list: no
// card, proposal or tool reaches this form.

import { useState, type FormEvent } from "react";
import { errorMessage } from "../api";
import { useLoad } from "../assistant/cards/kit";
import { useServer } from "../context";
import { onPress } from "../press";
import { Result } from "../ui";

/** The settings key (configuration.md). */
export const ALLOWED_MACROS_KEY = "safety.allowed_macros";

/** A macro name: 1 to 64 of `A-Z 0-9 _`. */
const MACRO_NAME = /^[A-Z0-9_]{1,64}$/;

/** The refusal for a name that is not one. */
export const MACRO_NAME_WORDS = "A macro name is 1–64 letters, digits or _.";

/** A typed name as it is stored (upper case, trimmed), or null when it is not a macro name. */
export function macroName(typed: string): string | null {
  const name = typed.trim().toUpperCase();
  return MACRO_NAME.test(name) ? name : null;
}

/** The stored list, as names: anything that is not a list of names reads as none. */
export function storedMacros(value: unknown): string[] {
  if (!Array.isArray(value)) return [];
  return value.filter((v): v is string => typeof v === "string").map((v) => v.toUpperCase());
}

interface SettingsDoc {
  version: number;
  resolved: { safety?: Record<string, unknown> };
}

type Outcome = { ok: boolean; text: string } | null;

export function AllowedMacros({ printerId }: { printerId: string }) {
  const server = useServer();
  const { data: doc, error, reload } = useLoad(
    () => server.getPrinterSettings(printerId as never) as Promise<unknown> as Promise<SettingsDoc>,
    printerId,
  );
  /** The list being edited; null while it is the saved one. */
  const [draft, setDraft] = useState<string[] | null>(null);
  const [typed, setTyped] = useState("");
  const [refused, setRefused] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<Outcome>(null);
  if (!doc) return error ? <p className="error">{error}</p> : <p className="muted small">Reading…</p>;

  const saved = storedMacros(doc.resolved.safety?.allowed_macros);
  const list = draft ?? saved;
  const changed = draft !== null && (draft.length !== saved.length || draft.some((m, i) => m !== saved[i]));
  const fieldId = `macro-${printerId}`;

  const add = (e: FormEvent) => {
    e.preventDefault();
    const name = macroName(typed);
    if (!name) {
      setRefused(MACRO_NAME_WORDS);
      return;
    }
    setRefused(null);
    setResult(null);
    setTyped("");
    if (!list.includes(name)) setDraft([...list, name]);
  };
  const remove = (name: string) => {
    setResult(null);
    setDraft(list.filter((m) => m !== name));
  };
  const save = () => {
    setBusy(true);
    setResult(null);
    server
      .changePrinterSettings(printerId as never, { set: { [ALLOWED_MACROS_KEY]: list }, base_version: doc.version } as never)
      .then(
        () => {
          setResult({ ok: true, text: "Saved." });
          setDraft(null);
        },
        (e: unknown) => setResult({ ok: false, text: errorMessage(e) }),
      )
      .finally(() => {
        setBusy(false);
        reload();
      });
  };

  return (
    <div className="stack" aria-label="Allowed macros">
      <strong>Allowed macros</strong>
      {list.length === 0 ? (
        <p className="muted small">None. A Klipper macro runs only if you allow it here.</p>
      ) : (
        <ul className="list" aria-label="Allowed macros list">
          {list.map((m) => (
            <li key={m} className="row">
              <code>{m}</code>
              <button type="button" className="link" aria-label={`Remove ${m}`} onClick={() => remove(m)}>
                Remove
              </button>
            </li>
          ))}
        </ul>
      )}
      <form className="row" onSubmit={add}>
        <label htmlFor={fieldId}>Macro</label>
        <input
          id={fieldId}
          value={typed}
          spellCheck={false}
          autoCapitalize="characters"
          maxLength={64}
          onChange={(e) => {
            setTyped(e.target.value);
            setRefused(null);
          }}
          placeholder="CLEAN_NOZZLE"
        />
        <button type="submit" className="outlined" disabled={typed.trim() === ""}>
          Add
        </button>
      </form>
      {refused && <p className="error small">{refused}</p>}
      <div className="row">
        <button type="button" className="primary" disabled={busy || !changed} onClick={onPress(save)}>
          Save macros
        </button>
        <Result result={result} />
      </div>
      <p className="muted small">Only you can change this list. An agent can never add a macro.</p>
    </div>
  );
}
