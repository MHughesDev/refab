// Phones & agents › Agents (desktop-app.md; W-10, ADR-0059): each grant that
// is not revoked, as one row with its name, when it was last used and
// `Revoke`. A grant has no scopes and no printers: what agents may do is the
// one access level (`AgentAccess`). `Connect another app` makes a grant
// named "Another app" and shows its paste block once.

import { useCallback, useEffect, useState } from "react";
import { errorMessage, type Grant, type InstallInfo } from "../api";
import { useApi } from "../context";
import { onPress } from "../press";
import { whenWord } from "../words";
import { CONNECT_WORDS, ConnectBlock } from "./AgentSetup";

/** A grant's second line: when it was last used, or that Stop everything paused it. */
export function lastUsedWords(g: Grant, nowMs: number = Date.now()): string {
  if (g.suspended) return "Paused by Stop everything";
  if (!g.last_used_at) return "Not used yet";
  const at = Date.parse(g.last_used_at);
  return Number.isNaN(at) ? "Not used yet" : `Last used ${whenWord(at, nowMs)}`;
}

export function Grants() {
  const api = useApi();
  const [grants, setGrants] = useState<Grant[] | null>(null);
  const [info, setInfo] = useState<InstallInfo | null>(null);
  /** The token just made: shown once in the block, then dropped by `Done`. */
  const [fresh, setFresh] = useState<string | null>(null);
  const [confirmRevoke, setConfirmRevoke] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      setGrants(await api.grants());
    } catch (e) {
      setError(errorMessage(e));
    }
  }, [api]);

  useEffect(() => {
    void load();
    api.installInfo().then(setInfo, () => setInfo(null));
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

  const connect = () =>
    void act(async () => {
      const created = await api.createGrant(CONNECT_WORDS.name);
      setFresh(created.token);
    });

  return (
    <section className="card" aria-label="Agents">
      <h2>Agents</h2>
      <ul className="list">
        {(grants ?? [])
          .filter((g) => !g.revoked)
          .map((g) => (
            <li key={g.agent_id} className="row">
              <strong>{g.name}</strong>
              <span className="note" data-testid={`grant-used-${g.agent_id}`}>
                {lastUsedWords(g)}
              </span>
              {confirmRevoke === g.agent_id ? (
                <button
                  type="button"
                  className="danger"
                  onClick={onPress(() =>
                    void act(async () => {
                      await api.revokeGrant(g.agent_id);
                      setConfirmRevoke(null);
                    }),
                  )}
                >
                  Revoke {g.name}
                </button>
              ) : (
                <button type="button" onClick={() => setConfirmRevoke(g.agent_id)}>
                  Revoke
                </button>
              )}
            </li>
          ))}
      </ul>
      {fresh && info ? (
        <ConnectBlock values={{ exe: info.exe, port: info.port, token: fresh }} onDone={() => setFresh(null)} />
      ) : (
        <button type="button" disabled={!info || fresh !== null} onClick={onPress(connect)}>
          {CONNECT_WORDS.button}
        </button>
      )}
      {error && <p className="error">{error}</p>}
    </section>
  );
}
