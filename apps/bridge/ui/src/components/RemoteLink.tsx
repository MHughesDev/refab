// Phones & agents' **Reach from anywhere** (ADR-0055; remote-link.md, "The
// Windows app" and "Security requirements"), and each phone's **Away from
// home** (W-11; called Remote access before) and **Disconnect**.
//
// Human-only and tray-only: every change is a person's click here, through
// the app's own commands (`set_remote_link`, `set_phone_remote`,
// `disconnect_remote_phone`), each with the press of its control. The `api`
// command has no route that changes any of it, and the Assistant's cards
// have no component for it: the chat cannot render or reach this.

import { useCallback, useEffect, useState } from "react";
import { RefabApiError, remoteLinkWords, remotePhonesWords, type RemoteLinkStatus } from "@refab/client";
import { errorMessage, type Phone } from "../api";
import { useApi, useServer } from "../context";
import { useLive } from "../live";
import { onPress } from "../press";
import { switchRemoteLink } from "../server";

/** How often the status line is read again while the page is open. */
export const REMOTE_POLL_MS = 10_000;

export const REMOTE_WORDS = {
  what: "Your paired phones can reach this PC from any network. Nothing else can.",
  perPhone: "Turning this on gives no phone access by itself: turn on Away from home for each phone you want to use away from home.",
  prompt: "Windows asks for administrator permission to add a firewall rule for it.",
  waiting: "Waiting for Windows' administrator prompt…",
  stopped: "Stop everything turned Reach from anywhere off. Turn it on again here when you are ready.",
  notHere: "This version of the Refab server cannot reach phones from other networks yet.",
  lapsed: "Not connected for 30 days: turn it on again to use it away from home.",
  /** The per-phone switch's label (W-11, ADR-0060 item 5). */
  away: "Away from home",
  noKey: "No remote access: pair this phone again to use it away from home.",
  connected: "Connected remotely",
} as const;

/** The paired phones connected over the link now, each with `Disconnect`. */
export function RemotePhones({ phones, onChanged }: { phones: Phone[]; onChanged: () => void }) {
  const api = useApi();
  const [error, setError] = useState<string | null>(null);
  const connected = phones.filter((p) => p.connected_remotely);
  if (connected.length === 0) return null;
  const disconnect = async (phoneId: string) => {
    setError(null);
    try {
      await api.disconnectRemotePhone(phoneId);
    } catch (e) {
      setError(errorMessage(e));
    }
    onChanged();
  };
  return (
    <div aria-label="Connected remotely now">
      <h3>Connected remotely now</h3>
      <ul className="list">
        {connected.map((p) => (
          <li key={p.phone_id} className="row">
            <span>{p.name}</span>
            <button type="button" onClick={onPress(() => void disconnect(p.phone_id))}>
              Disconnect {p.name}
            </button>
          </li>
        ))}
      </ul>
      {error && <p className="error">{error}</p>}
    </div>
  );
}

/** **Reach from anywhere**: the switch, what it does, its status line and the phones connected now. */
export function ReachFromAnywhere() {
  const api = useApi();
  const server = useServer();
  const live = useLive();
  const [status, setStatus] = useState<RemoteLinkStatus | null>(null);
  const [missing, setMissing] = useState(false);
  const [phones, setPhones] = useState<Phone[]>([]);
  const [asking, setAsking] = useState(false);
  const [working, setWorking] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const engaged = live.frame?.killSwitch?.engaged === true;

  const load = useCallback(async () => {
    try {
      setStatus(await server.getRemoteLink());
      setMissing(false);
    } catch (e) {
      if (e instanceof RefabApiError && e.status === 404) setMissing(true);
      else setError(errorMessage(e));
    }
    try {
      setPhones(await api.phones());
    } catch {
      // The phone list shows its own error.
    }
  }, [api, server]);

  // Read now, on every new event (Stop everything among them), and on a timer.
  useEffect(() => {
    void load();
  }, [load, engaged, live.eventSeq]);
  useEffect(() => {
    const timer = setInterval(() => void load(), REMOTE_POLL_MS);
    return () => clearInterval(timer);
  }, [load]);

  const change = async (enabled: boolean) => {
    setAsking(false);
    setWorking(true);
    setError(null);
    setNote(null);
    try {
      const done = await switchRemoteLink(api, enabled);
      setNote(done.note);
    } catch (e) {
      setError(errorMessage(e));
    }
    setWorking(false);
    await load();
  };

  const turnOff = onPress(() => void change(false));

  if (missing) {
    return (
      <section className="card" aria-label="Reach from anywhere">
        <h2>Reach from anywhere</h2>
        <p className="note">{REMOTE_WORDS.notHere}</p>
      </section>
    );
  }
  const on = status?.enabled === true;
  const connectedWords = status && on ? remotePhonesWords(status.phones_connected) : undefined;
  return (
    <section className="card" aria-label="Reach from anywhere">
      <h2>Reach from anywhere</h2>
      <div className="row">
        <input
          id="reach-from-anywhere"
          type="checkbox"
          role="switch"
          checked={on}
          disabled={status === null || working}
          // Turning on shows what it does first (the press is `Turn on`);
          // turning off is this click.
          onChange={(e) => (e.target.checked ? setAsking(true) : turnOff(e))}
        />
        <label htmlFor="reach-from-anywhere">Reach from anywhere</label>
      </div>
      <p className="muted small">{REMOTE_WORDS.what}</p>
      {asking && (
        <div className="confirm" role="group" aria-label="Turn on Reach from anywhere?">
          <p>{REMOTE_WORDS.what}</p>
          <p className="note">{REMOTE_WORDS.perPhone}</p>
          <p className="note">{REMOTE_WORDS.prompt}</p>
          <div className="row">
            <button type="button" className="primary" onClick={onPress(() => void change(true))}>
              Turn on
            </button>
            <button type="button" onClick={() => setAsking(false)}>
              Cancel
            </button>
          </div>
        </div>
      )}
      {working && <p className="note">{REMOTE_WORDS.waiting}</p>}
      {status && (
        <p data-testid="remote-link-status">
          {remoteLinkWords(status)}
          {connectedWords ? `. ${connectedWords}.` : ""}
        </p>
      )}
      {engaged && !on && <p className="note">{REMOTE_WORDS.stopped}</p>}
      {note && <p className="note">{note}</p>}
      {error && <p className="error">{error}</p>}
      <RemotePhones phones={phones} onChanged={() => void load()} />
    </section>
  );
}

/** A phone row's remote access: the switch, or why it has none; lapsed; connected now. */
export function PhoneRemote({ phone, onChanged }: { phone: Phone; onChanged: () => void }) {
  const api = useApi();
  const [error, setError] = useState<string | null>(null);
  const id = `remote-${phone.phone_id}`;
  if (!phone.link_key) return <span className="note">{REMOTE_WORDS.noKey}</span>;
  const change = async (on: boolean) => {
    setError(null);
    try {
      await api.setPhoneRemote(phone.phone_id, on);
    } catch (e) {
      setError(errorMessage(e));
    }
    onChanged();
  };
  return (
    <span className="row">
      <input
        id={id}
        type="checkbox"
        role="switch"
        checked={phone.remote === true}
        aria-label={`${REMOTE_WORDS.away} for ${phone.name}`}
        onChange={onPress((e) => void change(e.target.checked))}
      />
      <label htmlFor={id}>{REMOTE_WORDS.away}</label>
      {phone.remote_lapsed && !phone.remote && <span className="note">{REMOTE_WORDS.lapsed}</span>}
      {phone.connected_remotely && <span className="ok">{REMOTE_WORDS.connected}</span>}
      {error && <span className="error">{error}</span>}
    </span>
  );
}
