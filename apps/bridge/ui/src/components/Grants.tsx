import { useCallback, useEffect, useState, type FormEvent } from "react";
import { errorMessage, type Grant, type InstallInfo } from "../api";
import { useApi } from "../context";
import { onPress } from "../press";
import { AddToClaudeDesktop } from "./AddToClaudeDesktop";
import { AgentSetup } from "./AgentSetup";

/** The scopes a person can give an agent here. */
export const SCOPES = ["view", "design", "prepare", "print", "control"] as const;

/** A printer a grant may be limited to: its ID and its name. */
export interface PrinterChoice {
  id: string;
  name: string;
}

/**
 * A grant's printers in words (desktop-app.md, "Phones & agents"): `All
 * printers` for no list, else the names, an ID no longer known shown as
 * `a removed printer`.
 */
export function grantPrintersWords(printers: string[] | null, known: PrinterChoice[]): string {
  if (printers === null) return "All printers";
  if (printers.length === 0) return "No printers";
  return printers.map((id) => known.find((p) => p.id === id)?.name ?? "a removed printer").join(", ");
}

/**
 * A new token, shown once with a copy button. It lives only in this
 * component's parent state and is gone when the person closes it. `Copy`
 * goes through Rust: out of clipboard history, cleared after 60 s.
 */
export function TokenOnce({ token, onDone }: { token: string; onDone: () => void }) {
  const api = useApi();
  const [copied, setCopied] = useState<string | null>(null);
  const copy = async () => {
    try {
      await api.copySecretText(token);
      setCopied("Copied. It is cleared from the clipboard in 60 s.");
    } catch {
      setCopied("Select the token and press Ctrl+C.");
    }
  };
  return (
    <div className="token" role="alert">
      <p>
        <strong>Copy this token now.</strong> It is shown once; Refab cannot show it again.
      </p>
      <div className="row">
        <input aria-label="Agent token" readOnly value={token} onFocus={(e) => e.target.select()} size={48} />
        <button type="button" onClick={onPress(() => void copy())}>
          Copy
        </button>
        {copied && <span className="note">{copied}</span>}
      </div>
      <button type="button" onClick={onDone}>
        I have copied it
      </button>
    </div>
  );
}

export function Grants() {
  const api = useApi();
  const [grants, setGrants] = useState<Grant[] | null>(null);
  const [info, setInfo] = useState<InstallInfo | null>(null);
  const [name, setName] = useState("");
  const [scopes, setScopes] = useState<string[]>(["view"]);
  /** The printers the PC knows, for the picker and the grants' lines. */
  const [known, setKnown] = useState<PrinterChoice[]>([]);
  /** `All printers` (no list) or `Chosen printers`, and which are ticked. */
  const [allPrinters, setAllPrinters] = useState(true);
  const [chosen, setChosen] = useState<string[]>([]);
  /** The token just made, and for which grant: shown once, then dropped. */
  const [fresh, setFresh] = useState<{ agentId: string; token: string } | null>(null);
  /** The extension file `Add to Claude Desktop` just saved, shown with its token. */
  const [savedFile, setSavedFile] = useState<string | null>(null);
  const [setupFor, setSetupFor] = useState<string | null>(null);
  const [confirmRevoke, setConfirmRevoke] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  /** Claude on this PC's grant (W-08): no token to show, so no Set up or New token. */
  const [localId, setLocalId] = useState<string | null>(null);

  const load = useCallback(async () => {
    api.claudeOnThisPc().then(
      (c) => setLocalId(c.agent_id),
      () => setLocalId(null),
    );
    try {
      setGrants(await api.grants());
    } catch (e) {
      setError(errorMessage(e));
    }
  }, [api]);

  useEffect(() => {
    void load();
    api.installInfo().then(setInfo, () => setInfo(null));
    // Names only: grants still work without them.
    Promise.resolve()
      .then(() => api.printers())
      .then(
        (rows) => setKnown(rows.map((r) => ({ id: r.printer_id, name: r.name }))),
        () => setKnown([]),
      );
  }, [load, api]);

  const act = async (f: () => Promise<void>) => {
    setError(null);
    try {
      await f();
      await load();
    } catch (e) {
      setError(errorMessage(e));
    }
  };

  const create = (e: FormEvent) => {
    e.preventDefault();
    void act(async () => {
      // Only printers still on the list, in the list's order.
      const printers = allPrinters ? null : known.filter((p) => chosen.includes(p.id)).map((p) => p.id);
      if (printers !== null && printers.length === 0) return;
      const created = await api.createGrant(name.trim(), scopes, printers);
      setName("");
      setAllPrinters(true);
      setChosen([]);
      setSavedFile(null);
      setFresh({ agentId: created.grant.agent_id, token: created.token });
      setSetupFor(created.grant.agent_id);
    });
  };

  const newToken = (agentId: string) =>
    void act(async () => {
      setSavedFile(null);
      setFresh({ agentId, token: await api.rotateGrantToken(agentId) });
      setSetupFor(agentId);
    });

  const toggle = (scope: string, on: boolean) =>
    setScopes((s) => (on ? [...s.filter((x) => x !== scope), scope] : s.filter((x) => x !== scope)));
  const pick = (printerId: string, on: boolean) =>
    setChosen((c) => (on ? [...c.filter((x) => x !== printerId), printerId] : c.filter((x) => x !== printerId)));
  const noPrinterChosen = !allPrinters && !known.some((p) => chosen.includes(p.id));

  return (
    <section className="card" aria-label="Agents">
      <h2>Agents</h2>
      <p className="note">
        An agent (an MCP client on this PC) gets a token with the scopes you choose. Approvals, Stop and the kill switch
        stay with you.
      </p>
      {fresh && savedFile && (
        <p className="note" role="status">
          Saved {savedFile}. Open it to add Refab to Claude Desktop, and paste this token when Claude Desktop asks for the Refab agent
          token.
        </p>
      )}
      {fresh && (
        <TokenOnce
          token={fresh.token}
          onDone={() => {
            setFresh(null);
            setSavedFile(null);
          }}
        />
      )}
      <AddToClaudeDesktop
        onAdded={(added) => {
          setError(null);
          setSavedFile(added.file);
          setFresh({ agentId: added.grant.agent_id, token: added.token });
          void load();
        }}
      />
      <ul className="list">
        {(grants ?? []).map((g) => (
          <li key={g.agent_id} className="stack">
            <div className="row">
              <strong>{g.name}</strong>
              <span className="note">
                {g.kind}: {g.scopes.join(", ")}
                {g.revoked ? " (revoked)" : g.suspended ? " (suspended by the kill switch)" : ""}
              </span>
              <span className="note" data-testid={`grant-printers-${g.agent_id}`}>
                {grantPrintersWords(g.printers, known)}
              </span>
              {!g.revoked && (
                <>
                  {info && g.agent_id !== localId && (
                    <button type="button" aria-expanded={setupFor === g.agent_id} onClick={() => setSetupFor(setupFor === g.agent_id ? null : g.agent_id)}>
                      Set up
                    </button>
                  )}
                  {g.agent_id !== localId && (
                    <button type="button" onClick={onPress(() => newToken(g.agent_id))}>
                      New token
                    </button>
                  )}
                  {confirmRevoke === g.agent_id ? (
                    <button
                      type="button"
                      className="danger"
                      onClick={onPress(() =>
                        void act(async () => {
                          await api.revokeGrant(g.agent_id);
                          setConfirmRevoke(null);
                          if (fresh?.agentId === g.agent_id) setFresh(null);
                        })
                      )}
                    >
                      Revoke {g.name}
                    </button>
                  ) : (
                    <button type="button" onClick={() => setConfirmRevoke(g.agent_id)}>
                      Revoke
                    </button>
                  )}
                </>
              )}
            </div>
            {!g.revoked && info && setupFor === g.agent_id && (
              <AgentSetup info={info} token={fresh?.agentId === g.agent_id ? fresh.token : null} onNewToken={() => newToken(g.agent_id)} />
            )}
          </li>
        ))}
      </ul>
      <form onSubmit={onPress(create)}>
        <div className="row">
          <label htmlFor="grant-name">Name</label>
          <input id="grant-name" value={name} onChange={(e) => setName(e.target.value)} maxLength={80} />
        </div>
        <fieldset className="row">
          <legend>Scopes</legend>
          {SCOPES.map((s) => (
            <label key={s}>
              <input type="checkbox" checked={scopes.includes(s)} onChange={(e) => toggle(s, e.target.checked)} /> {s}
            </label>
          ))}
        </fieldset>
        <fieldset className="stack">
          <legend>Printers</legend>
          <div className="row">
            <label>
              <input type="radio" name="grant-printers" checked={allPrinters} onChange={() => setAllPrinters(true)} /> All printers
            </label>
            <label>
              <input type="radio" name="grant-printers" checked={!allPrinters} onChange={() => setAllPrinters(false)} /> Chosen printers
            </label>
          </div>
          {!allPrinters &&
            (known.length === 0 ? (
              <p className="note">No printers yet. Add a printer first, or give this agent all printers.</p>
            ) : (
              <div className="row">
                {known.map((p) => (
                  <label key={p.id}>
                    <input type="checkbox" checked={chosen.includes(p.id)} onChange={(e) => pick(p.id, e.target.checked)} /> {p.name}
                  </label>
                ))}
              </div>
            ))}
          {noPrinterChosen && known.length > 0 && <p className="note">Tick at least one printer.</p>}
        </fieldset>
        <button type="submit" disabled={!name.trim() || scopes.length === 0 || noPrinterChosen}>
          Create agent token
        </button>
      </form>
      {error && <p className="error">{error}</p>}
    </section>
  );
}
