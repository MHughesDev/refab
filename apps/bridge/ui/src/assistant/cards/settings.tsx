// The Assistant's settings in the window's chat (ADR-0038; app-socket.md
// "Settings", "Proposals", "Cards"; M1-32): the `SettingsCard` section
// `assistant` (Settings → Assistant as a card, no ID) and the `proposal`
// section. Everything is read from the server; each button acts only from a
// click in this window, whose press goes with its one route (press.ts), and
// nothing goes through the socket. A key is never typed in a card: the card
// shows only whether one is set, and `Enter in Settings` opens Settings.
//
// The window takes one press per command, so after a save that moved where
// requests go the card asks for Check connection instead of running it on
// its own (app-socket.md, "Settings", as built).

import { useState, type FormEvent } from "react";
import {
  ADDRESS_HINT,
  ADDRESS_LINE,
  assistantValues,
  changeFrom,
  changesTarget,
  checkAfterSave,
  checkRefusal,
  checkView,
  chooseProvider,
  formFrom,
  formProblem,
  isAssistantProposal,
  keyState,
  keyStatusText,
  OPENAI_COMPATIBLE_LINE,
  PROPOSAL_OUTCOME_WORDS,
  PROVIDER_CHOICES,
  proposalByWords,
  proposalChange,
  proposalReasonWords,
  usageLine,
  keyWords,
  valueWords,
  type AssistantCheck,
  type AssistantDocument,
  type AssistantForm,
  type Proposal,
  type ProposalItem,
} from "@refab/client";
import { errorCode, errorMessage } from "../../api";
import { useServer } from "../../context";
import { onPress } from "../../press";
import { Result } from "../../ui";
import { CardFrame, Loading, idOf, useLoad, type CardProps } from "./kit";

type Outcome = { ok: boolean; text: string } | null;

/** The server's reasons a check did not run, in the shared words; anything else (no press, server down) in the window's. */
const CHECK_REFUSALS = new Set(["check_running", "rate_limited", "usage_cap_reached", "turned_off"]);

function refusalWords(e: unknown): string {
  const code = errorCode(e);
  return code && CHECK_REFUSALS.has(code) ? checkRefusal(code) : errorMessage(e);
}

/** The one line a check shows: its mark's word and the server's words, or why it did not run. */
function CheckLine({ check, refused }: { check?: AssistantCheck | null; refused?: string | null }) {
  if (refused) {
    return (
      <p className="error" role="status">
        {refused}
      </p>
    );
  }
  if (!check) return null;
  const v = checkView(check);
  return (
    <p role="status" className={v.tone === "ok" ? "ok" : "attention"}>
      <strong>{v.label}.</strong> {v.message}
    </p>
  );
}

/** `Check connection`, from a click in this window only. */
function useCheck() {
  const server = useServer();
  const [busy, setBusy] = useState(false);
  const [shown, setShown] = useState<{ check?: AssistantCheck | null; refused?: string | null } | null>(null);
  const run = () => {
    setBusy(true);
    server
      .checkAssistantConnection()
      .then(
        (check) => setShown({ check }),
        (e: unknown) => setShown({ refused: refusalWords(e) }),
      )
      .finally(() => setBusy(false));
  };
  return { busy, shown, setShown, run };
}

/** `SettingsCard` (`assistant`): Settings → Assistant in a card. */
export function AssistantSection() {
  const server = useServer();
  const { data, error, reload } = useLoad<AssistantDocument>(() => server.getAssistant(), "assistant");
  const [form, setForm] = useState<AssistantForm | null>(null);
  const [doc, setDoc] = useState<AssistantDocument | null>(null);
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<Outcome>(null);
  const [askCheck, setAskCheck] = useState(false);
  const check = useCheck();
  const saved = doc ?? data;
  if (!saved) return <Loading error={error} />;
  const f = form ?? formFrom(saved.settings);
  const set = (next: AssistantForm) => setForm(next);
  const change = changeFrom(saved.settings, f);
  const problem = formProblem(f);
  const key = keyState(saved, f);
  const save = (e: FormEvent) => {
    e.preventDefault();
    if (!change) return;
    setBusy(true);
    setResult(null);
    server
      .changeAssistantSettings(change)
      .then(
        (after) => {
          setAskCheck(checkAfterSave(saved.settings, after.settings));
          setDoc(after);
          setForm(formFrom(after.settings));
          check.setShown(null);
          setResult({ ok: true, text: "Saved." });
        },
        (err: unknown) => {
          if (errorCode(err) === "version_conflict") {
            setDoc(null);
            setForm(null);
            reload();
            setResult({ ok: false, text: "The settings changed since. Check them and save again." });
            return;
          }
          setResult({ ok: false, text: errorMessage(err) });
        },
      )
      .finally(() => setBusy(false));
  };
  const shownCheck = check.shown ?? { check: saved.check };
  return (
    <form className="stack" onSubmit={onPress(save)} aria-label="Assistant settings">
      <fieldset>
        <legend>Model provider</legend>
        {PROVIDER_CHOICES.map((c) => (
          <label key={c.provider} className="choice">
            <input type="radio" name="assistant-provider" checked={f.provider === c.provider} onChange={() => set(chooseProvider(f, c.provider))} />
            <span>
              {c.label} <span className="muted small">{c.line}</span>
            </span>
          </label>
        ))}
      </fieldset>
      {f.provider === "openai_compatible" && (
        <>
          <p className="muted small">{OPENAI_COMPATIBLE_LINE}</p>
          <div className="field">
            <label htmlFor="assistant-address">Address</label>
            <input id="assistant-address" value={f.baseUrl} placeholder={ADDRESS_HINT} maxLength={2048} onChange={(e) => set({ ...f, baseUrl: e.target.value })} />
            <span className="muted small">{ADDRESS_LINE}</span>
          </div>
        </>
      )}
      {f.provider !== "none" && (
        <>
          <div className="field">
            <label htmlFor="assistant-model">Model</label>
            <input id="assistant-model" value={f.model} maxLength={128} onChange={(e) => set({ ...f, model: e.target.value })} />
          </div>
          <p>
            Key: {keyStatusText(key)}{" "}
            <span className="muted small">Keys are entered only in Settings.</span>
          </p>
        </>
      )}
      <div className="field-row">
        <div className="field">
          <label htmlFor="assistant-cap">Monthly limit (tokens)</label>
          <input id="assistant-cap" inputMode="numeric" value={f.cap} onChange={(e) => set({ ...f, cap: e.target.value })} />
          <span className="muted small">{usageLine(saved.usage)}</span>
        </div>
        <div className="field">
          <label htmlFor="assistant-retention">Keep chat for (days)</label>
          <input id="assistant-retention" inputMode="numeric" value={f.retention} onChange={(e) => set({ ...f, retention: e.target.value })} />
        </div>
      </div>
      <CheckLine check={shownCheck.check} refused={shownCheck.refused} />
      {askCheck && !check.shown && <p className="muted small">The address or model changed: check the connection.</p>}
      {problem && f.provider !== saved.settings.provider && <p className="muted small">{problem}</p>}
      <div className="card-actions">
        {saved.settings.provider !== "none" && (
          <button type="button" className="outlined" disabled={check.busy || busy} onClick={onPress(check.run)}>
            Check connection
          </button>
        )}
        <button type="submit" className="primary" disabled={busy || !change}>
          Save
        </button>
      </div>
      <Result result={result} />
    </form>
  );
}

/** A proposed value as the person may change it before saving. */
function ProposedField({ item, value, onChange }: { item: ProposalItem; value: unknown; onChange: (v: unknown) => void }) {
  const id = `proposed-${item.key}`;
  const label = `${keyWords(item.key)}, proposed`;
  if (item.key === "assistant.provider") {
    return (
      <select id={id} aria-label={label} value={String(value)} onChange={(e) => onChange(e.target.value)}>
        {PROVIDER_CHOICES.map((c) => (
          <option key={c.provider} value={c.provider}>
            {c.label}
          </option>
        ))}
      </select>
    );
  }
  const numeric = typeof item.proposed === "number" || typeof item.now === "number";
  return (
    <input
      id={id}
      aria-label={label}
      inputMode={numeric ? "numeric" : undefined}
      value={value === null || value === undefined ? "" : String(value)}
      onChange={(e) => {
        const t = e.target.value;
        if (!numeric) onChange(t.trim() === "" ? null : t);
        else onChange(t.trim() === "" ? null : Number(t));
      }}
    />
  );
}

/** `SettingsCard` (`proposal`): a change an agent proposed, read by its ID. */
export function ProposalSection({ proposalId, printerId, open }: { proposalId: string; printerId: string; open: CardProps["open"] }) {
  const server = useServer();
  const { data, error, reload } = useLoad<Proposal>(() => server.getProposal(proposalId), proposalId);
  const [drafts, setDrafts] = useState<Record<string, unknown>>({});
  const [now, setNow] = useState<{ version: number; values: Record<string, unknown> } | null>(null);
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<Outcome>(null);
  const [askCheck, setAskCheck] = useState(false);
  const check = useCheck();
  if (!data) return <Loading error={error} />;
  const p = data;
  if ((p.scope === "printer" && printerId !== "" && p.id !== printerId) || (p.scope === "install" && printerId !== "")) {
    return <p className="muted">This suggestion is for something else.</p>;
  }
  const assistant = isAssistantProposal(p);
  const waiting = p.state === "waiting";
  const valueOf = (i: ProposalItem) => (i.key in drafts ? drafts[i.key] : i.proposed);
  const nowOf = (i: ProposalItem) => (now ? now.values[i.key] : i.now);
  const invalid = p.items.some((i) => typeof valueOf(i) === "number" && !Number.isFinite(valueOf(i) as number));
  const save = () => {
    const set: Record<string, unknown> = {};
    const unset: string[] = [];
    for (const i of p.items) {
      const v = valueOf(i);
      if (v === null) unset.push(i.key);
      else set[i.key] = v;
    }
    let change;
    try {
      change = proposalChange({ set, unset }, now?.version ?? p.base_version, p.proposal_id);
    } catch (e) {
      setResult({ ok: false, text: errorMessage(e) });
      return;
    }
    setBusy(true);
    setResult(null);
    // The PATCH goes first, from this click's press; nothing is read before it.
    server
      .changeAssistantSettings(change)
      .then((after) => {
        setAskCheck(changesTarget(change) && after.settings.provider !== "none");
        reload();
      })
      .catch((err: unknown) => {
        if (errorCode(err) === "version_conflict") {
          server.getAssistant().then(
            (doc) => {
              const values = assistantValues(doc.settings) as Record<string, unknown>;
              setNow({ version: doc.settings.version, values: Object.fromEntries(p.items.map((i) => [i.key, values[i.key]])) });
              setResult({ ok: false, text: "The settings changed since. Check the values now and save again." });
            },
            () => setResult({ ok: false, text: "The settings changed since. Try again." }),
          );
          return;
        }
        if (errorCode(err) === "proposal_closed") reload();
        setResult({ ok: false, text: errorMessage(err) });
      })
      .finally(() => setBusy(false));
  };
  const dismiss = () => {
    setBusy(true);
    server
      .dismissProposal(p.proposal_id)
      .then(
        () => reload(),
        (err: unknown) => setResult({ ok: false, text: errorMessage(err) }),
      )
      .finally(() => setBusy(false));
  };
  const reason = proposalReasonWords(p);
  return (
    <div className="stack">
      <p className="muted small">{proposalByWords(p)}</p>
      <table className="facts-table" aria-label="Suggested change">
        <thead>
          <tr>
            <th scope="col">Setting</th>
            <th scope="col">Now</th>
            <th scope="col">Proposed</th>
          </tr>
        </thead>
        <tbody>
          {p.items.map((i) => (
            <tr key={i.key}>
              <th scope="row">
                {keyWords(i.key)} {i.class === "safety" && <span className="muted small">Safety</span>}
              </th>
              <td>{valueWords(i.key, nowOf(i))}</td>
              <td>
                {waiting && assistant ? (
                  <ProposedField item={i} value={valueOf(i)} onChange={(v) => setDrafts((d) => ({ ...d, [i.key]: v }))} />
                ) : (
                  valueWords(i.key, valueOf(i))
                )}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      {reason && <p className="muted">{reason}</p>}
      {waiting ? (
        <div className="card-actions">
          <button type="button" className="outlined" disabled={busy} onClick={onPress(dismiss)}>
            Not now
          </button>
          {assistant ? (
            <button type="button" className="primary" disabled={busy || invalid} onClick={onPress(save)}>
              Save
            </button>
          ) : (
            p.scope === "printer" && (
              <button type="button" className="primary" onClick={() => open({ printerId: p.id })}>
                Open the printer
              </button>
            )
          )}
        </div>
      ) : (
        <p role="status">
          <strong>{PROPOSAL_OUTCOME_WORDS[p.state as Exclude<Proposal["state"], "waiting">]}</strong>
        </p>
      )}
      {assistant && p.state === "saved" && (
        <>
          {askCheck && !check.shown && <p className="muted small">The address or model changed: check the connection.</p>}
          {check.shown && <CheckLine check={check.shown.check} refused={check.shown.refused} />}
          <div className="card-actions">
            <button type="button" className="outlined" disabled={check.busy} onClick={onPress(check.run)}>
              Check connection
            </button>
          </div>
        </>
      )}
      <Result result={result} />
    </div>
  );
}

/** The `SettingsCard` sections this file draws, if `node` is one of them. */
export function assistantSettingsBody(node: CardProps["node"], open: CardProps["open"]) {
  const section = idOf(node, "section");
  if (section === "assistant") return { title: "Assistant", body: <AssistantSection /> };
  if (section === "proposal") {
    return { title: "Suggested change", body: <ProposalSection proposalId={idOf(node, "proposalId")} printerId={idOf(node, "printerId")} open={open} /> };
  }
  return null;
}

/** `SettingsCard` for the two sections above, in its frame. */
export function AssistantSettingsCard({ node, open }: CardProps) {
  const drawn = assistantSettingsBody(node, open);
  if (!drawn) return null;
  return (
    <CardFrame label={drawn.title} title={drawn.title}>
      {drawn.body}
    </CardFrame>
  );
}
