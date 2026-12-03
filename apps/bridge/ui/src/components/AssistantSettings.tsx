// Settings › Assistant (desktop-app.md; app-ui.md, "Settings → Assistant";
// ADR-0038; W-04): the same settings, words and order as the phone's.
//
// Nothing here changes by itself: choosing a provider, typing an address or
// a model only changes the form. `Save` (a click, with its press) sends the
// form as one change with the version it was made on; `Check connection` is
// its own click. A key is typed in the window's own password field and goes
// to Rust (`set_model_api_key`, `set_openai_compatible_api_key`), which
// sends it to the server with the saved address's origin; it never goes
// through the `api` gateway, never comes back, and the field is cleared.

import { useCallback, useEffect, useState, type FormEvent } from "react";
import { errorCode, errorMessage } from "../api";
import { useApi, useServer } from "../context";
import { onPress } from "../press";
import type { AssistantCheck, AssistantOverview, AssistantSettings as Settings } from "../server";
import { Result } from "../ui";

type Provider = Settings["provider"];

export const PROVIDERS: { value: Provider; label: string; line: string }[] = [
  { value: "anthropic", label: "Anthropic", line: "Claude, with your Anthropic API key." },
  { value: "openai_compatible", label: "OpenAI-compatible", line: "A cloud provider, or a model on this PC or your network." },
  { value: "off", label: "Off", line: "No built-in Assistant. Use an agent on your PC instead." },
];

/** The default Anthropic model (app-ui.md). */
export const ANTHROPIC_MODEL = "claude-sonnet-5-5";

/** `1.2 M`, `350 k`, `900`. */
export function tokensWord(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1).replace(/\.0$/, "")} M`;
  if (n >= 1_000) return `${Math.round(n / 1_000)} k`;
  return String(n);
}

/** `1.2 M of 5 M tokens this month`, with `about` when estimated. */
export function usageLine(usage: AssistantOverview["usage"]): string {
  const used = `${usage.estimated ? "about " : ""}${tokensWord(usage.used_tokens)}`;
  return usage.cap_tokens ? `${used} of ${tokensWord(usage.cap_tokens)} tokens this month` : `${used} tokens this month`;
}

/** The fields the form changed, as one change. */
export function changeOf(saved: Settings, form: Settings): Partial<Omit<Settings, "version">> {
  const change: Partial<Omit<Settings, "version">> = {};
  if (form.provider !== saved.provider) change.provider = form.provider;
  if (form.provider === "openai_compatible" && (form.base_url ?? "") !== (saved.base_url ?? "")) change.base_url = form.base_url;
  if (form.provider !== "off" && form.model !== saved.model) change.model = form.model;
  if (form.monthly_cap_tokens !== saved.monthly_cap_tokens) change.monthly_cap_tokens = form.monthly_cap_tokens;
  if (form.retention_days !== saved.retention_days) change.retention_days = form.retention_days;
  return change;
}

/** What stops `Save` being offered, if anything. */
export function formProblem(form: Settings): string | null {
  if (form.provider === "openai_compatible" && !(form.base_url ?? "").trim()) return "Enter the address first.";
  if (form.provider !== "off" && !form.model.trim()) return "Enter a model.";
  return null;
}

const CHECK_MARK: Record<AssistantCheck["outcome"], string> = {
  works: "Works",
  no_tool_calls: "Can't use tools",
  key_refused: "Key refused",
  unreachable: "Can't reach it",
};

function KeyField({ overview, provider, onSaved }: { overview: AssistantOverview; provider: Provider; onSaved: () => void }) {
  const tray = useApi();
  const [value, setValue] = useState("");
  const [open, setOpen] = useState(false);
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);
  if (provider === "off") return null;
  const anthropic = provider === "anthropic";
  const key = anthropic ? overview.keys.model_api_key : overview.keys.openai_compatible_api_key;
  const compat = overview.keys.openai_compatible_api_key;
  const state = anthropic
    ? key?.set
      ? "Set"
      : "Not set"
    : compat?.set
      ? compat.matches
        ? `Set for ${compat.origin ?? "this address"}`
        : "Enter it again for the new address"
      : "Not set";
  const save = async (e: FormEvent) => {
    e.preventDefault();
    const typed = value;
    setValue("");
    setResult(null);
    try {
      if (anthropic) await tray.setModelApiKey(typed);
      else await tray.setOpenAiCompatibleApiKey(typed);
      setOpen(false);
      setResult({ ok: true, text: "Saved. The key is stored encrypted on this PC." });
      onSaved();
    } catch (err) {
      setResult({ ok: false, text: errorMessage(err) });
    }
  };
  const remove = async () => {
    setResult(null);
    try {
      await tray.removeModelApiKey(anthropic ? "model-api-key" : "openai-compatible-api-key");
      setResult({ ok: true, text: "Removed." });
      onSaved();
    } catch (err) {
      setResult({ ok: false, text: errorMessage(err) });
    }
  };
  return (
    <div className="stack">
      <div className="row">
        <strong>API key</strong>
        {!anthropic && <span className="muted">Optional</span>}
        <span>{state}</span>
        <button type="button" className="outlined" onClick={() => setOpen(true)}>
          {key?.set && (anthropic || compat?.matches) ? "Replace" : "Enter key"}
        </button>
        {key?.set && (
          <button type="button" className="outlined" onClick={onPress(() => void remove())}>
            Remove
          </button>
        )}
      </div>
      {!anthropic && <p className="muted small">Most models on your own PC need no key.</p>}
      {open && (
        <form className="row" onSubmit={onPress(save)}>
          <label htmlFor="assistant-key">{anthropic ? "Anthropic API key" : "Key for this address"}</label>
          <input id="assistant-key" type="password" autoComplete="off" spellCheck={false} value={value} onChange={(e) => setValue(e.target.value)} />
          <button type="submit" disabled={!value.trim()}>
            Save key
          </button>
        </form>
      )}
      <Result result={result} />
    </div>
  );
}

export function AssistantSettings({ onSetUpAgent }: { onSetUpAgent?: () => void }) {
  const server = useServer();
  const [overview, setOverview] = useState<AssistantOverview | null>(null);
  const [form, setForm] = useState<Settings | null>(null);
  const [models, setModels] = useState<string[] | null>(null);
  const [check, setCheck] = useState<AssistantCheck | null>(null);
  const [checkAgain, setCheckAgain] = useState(false);
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      const o = await server.assistantOverview();
      setOverview(o);
      setForm(o.settings);
      setCheck(o.check);
      setError(null);
    } catch (e) {
      setError(errorMessage(e));
    }
  }, [server]);
  useEffect(() => {
    void load();
  }, [load]);

  if (error && !overview) return <p className="error">{error}</p>;
  if (!overview || !form) return <p className="muted">Reading…</p>;

  const saved = overview.settings;
  const change = changeOf(saved, form);
  const problem = formProblem(form);
  const changed = Object.keys(change).length > 0;
  const set = (patch: Partial<Settings>) => setForm({ ...form, ...patch });

  const save = async () => {
    setResult(null);
    try {
      const o = await server.saveAssistantSettings(change, saved.version);
      const needsCheck = "provider" in change || "base_url" in change || "model" in change;
      setOverview(o);
      setForm(o.settings);
      setCheck(o.check);
      setCheckAgain(needsCheck && o.settings.provider !== "off");
      setResult({ ok: true, text: "Saved." });
    } catch (e) {
      if (errorCode(e) === "version_conflict") {
        await load();
        setResult({ ok: false, text: "These settings changed elsewhere. Here they are now." });
      } else {
        setResult({ ok: false, text: errorMessage(e) });
      }
    }
  };
  const runCheck = async () => {
    setCheckAgain(false);
    try {
      setCheck(await server.checkAssistant());
    } catch (e) {
      setResult({ ok: false, text: errorMessage(e) });
    }
  };
  const choose = async () => {
    try {
      setModels(await server.assistantModels());
    } catch (e) {
      setModels([]);
      setResult({ ok: false, text: errorMessage(e) });
    }
  };

  return (
    <div className="stack">
      <fieldset className="stack">
        <legend>Model provider</legend>
        {PROVIDERS.map((p) => (
          <label key={p.value} className="row">
            <input
              type="radio"
              name="assistant-provider"
              value={p.value}
              checked={form.provider === p.value}
              onChange={() => set({ provider: p.value, model: p.value === "anthropic" && !form.model ? ANTHROPIC_MODEL : form.model })}
            />
            <span>
              {p.label} <span className="muted small">· {p.line}</span>
            </span>
          </label>
        ))}
        {form.provider === "openai_compatible" && <p className="muted small">Smaller models may use tools less reliably.</p>}
      </fieldset>
      {form.provider === "off" && (
        <p className="muted">
          Use Claude Code, Claude Desktop or another agent on this PC.{" "}
          {onSetUpAgent && (
            <button type="button" className="link" onClick={onSetUpAgent}>
              Set up an agent
            </button>
          )}
        </p>
      )}
      {form.provider === "openai_compatible" && (
        <div className="field">
          <label htmlFor="assistant-address">Address</label>
          <input id="assistant-address" placeholder="http://127.0.0.1:11434/v1" value={form.base_url ?? ""} onChange={(e) => set({ base_url: e.target.value })} />
          <p className="muted small">http only for this PC or your local network; https for anything else.</p>
        </div>
      )}
      {form.provider !== "off" && (
        <div className="field">
          <label htmlFor="assistant-model">Model</label>
          <div className="row">
            <input id="assistant-model" value={form.model} onChange={(e) => set({ model: e.target.value })} list="assistant-models" />
            {form.provider === "openai_compatible" && saved.provider === "openai_compatible" && saved.base_url && (
              <button type="button" className="outlined" onClick={() => void choose()}>
                Choose…
              </button>
            )}
          </div>
          {models && models.length > 0 && (
            <ul className="list" aria-label="Models this address offers">
              {models.map((m) => (
                <li key={m}>
                  <button type="button" className="link" onClick={() => set({ model: m })}>
                    {m}
                  </button>
                </li>
              ))}
            </ul>
          )}
        </div>
      )}
      <KeyField overview={overview} provider={saved.provider === form.provider ? form.provider : "off"} onSaved={() => void load()} />
      {saved.provider !== "off" && form.provider === saved.provider && (
        <div className="row">
          <button type="button" className="outlined" onClick={onPress(() => void runCheck())}>
            Check connection
          </button>
          {check && (
            <span className={check.outcome === "works" ? "ok" : "error"}>
              {CHECK_MARK[check.outcome]}. {check.message}
            </span>
          )}
          {checkAgain && <span className="note">Check the connection for the new settings.</span>}
        </div>
      )}
      <div className="field">
        <label htmlFor="assistant-cap">Monthly limit</label>
        <input
          id="assistant-cap"
          type="number"
          min={0}
          value={form.monthly_cap_tokens ?? ""}
          onChange={(e) => set({ monthly_cap_tokens: e.target.value === "" ? null : Math.max(0, Math.round(Number(e.target.value))) })}
        />
        <p className="muted small">{usageLine(overview.usage)}</p>
        {overview.usage.estimated && <p className="muted small">This address doesn't report usage, so Refab estimates it.</p>}
      </div>
      <div className="field">
        <label htmlFor="assistant-keep">Keep chat for</label>
        <input id="assistant-keep" type="number" min={1} value={form.retention_days} onChange={(e) => set({ retention_days: Math.max(1, Math.round(Number(e.target.value))) })} />
        <span className="muted small">days</span>
      </div>
      <div className="row">
        <button type="button" className="primary" disabled={!changed || problem !== null} title={problem ?? undefined} onClick={onPress(() => void save())}>
          Save
        </button>
        {problem && changed && <span className="muted small">{problem}</span>}
        <Result result={result} />
      </div>
    </div>
  );
}
