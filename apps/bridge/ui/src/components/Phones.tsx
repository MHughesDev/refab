import { useCallback, useEffect, useState } from "react";
import { errorMessage, type FirewallView, type Phone, type PhoneAccess, type QrView } from "../api";
import { useApi } from "../context";
import { onPress } from "../press";
import { PhonesFirewallNote } from "./Firewall";
import { PhoneRemote } from "./RemoteLink";

/** `m:ss` until `expiresAt`, never negative. */
export function remaining(expiresAt: number, now: number): string {
  const seconds = Math.max(0, Math.ceil((expiresAt - now) / 1000));
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
}

/**
 * The phone-pairing QR code (`POST /v1/pairing/qr` through the tray). It
 * shows when it expires, counts down, and is replaced by a fresh one when
 * it expires or on "New code". Only the image is shown: the code inside it
 * is never written out as text. `remote` (the welcome screen's tick, W-09)
 * goes with the request; a change makes a new code.
 */
export function PairingQr({ remote = false }: { remote?: boolean } = {}) {
  const api = useApi();
  const [qr, setQr] = useState<QrView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [now, setNow] = useState(() => Date.now());

  const refresh = useCallback(async () => {
    setError(null);
    try {
      setQr(remote ? await api.pairingQr(true) : await api.pairingQr());
    } catch (e) {
      setQr(null);
      setError(errorMessage(e));
    }
  }, [api, remote]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  // The countdown.
  useEffect(() => {
    const tick = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(tick);
  }, []);

  // A fresh code when this one expires.
  const expiresAt = qr ? Date.parse(qr.expires_at) : NaN;
  useEffect(() => {
    if (Number.isNaN(expiresAt)) return;
    const wait = Math.max(1000, expiresAt - Date.now());
    const timer = setTimeout(() => void refresh(), wait);
    return () => clearTimeout(timer);
  }, [expiresAt, refresh]);

  return (
    <div className="qr" aria-label="Pairing code">
      {qr && (
        <>
          <img
            alt="QR code: scan it with the Refab app on your phone"
            src={`data:image/svg+xml;charset=utf-8,${encodeURIComponent(qr.svg)}`}
            width={240}
            height={240}
          />
          <p data-testid="qr-expiry">
            Expires in {remaining(expiresAt, now)} (at{" "}
            {new Date(expiresAt).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}). A new code
            appears when it expires.
          </p>
          {qr.address && <p className="note">The phone connects to {qr.address}.</p>}
        </>
      )}
      {error && <p className="error">{error}</p>}
      <button type="button" onClick={() => void refresh()}>
        New code
      </button>
    </div>
  );
}

/** The tick under every pairing code (W-09; W-11, ADR-0060 item 5). */
export const AWAY_TICK = "Also let this phone reach Refab away from home";

/**
 * A pairing code with the away-from-home tick under it, on by default
 * (W-11, ADR-0060 item 5): a phone paired with it ticked gets its own
 * `Away from home` switch on, and the remote link turns on. Unticking it
 * makes a new code; `New code` keeps the tick as shown. The tick goes with
 * `pairing_qr` (the window's own command), never in the code.
 */
export function PairingCode({ id = "pairing-away" }: { id?: string } = {}) {
  const [away, setAway] = useState(true);
  return (
    <div className="stack">
      <PairingQr remote={away} />
      <div className="row">
        <input id={id} type="checkbox" checked={away} onChange={(e) => setAway(e.target.checked)} />
        <label htmlFor={id}>{AWAY_TICK}</label>
      </div>
    </div>
  );
}

/** The paired phones; each can be removed (its credential stops at once). */
export function PhoneList() {
  const api = useApi();
  const [phones, setPhones] = useState<Phone[] | null>(null);
  const [confirming, setConfirming] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      setPhones(await api.phones());
    } catch (e) {
      setError(errorMessage(e));
    }
  }, [api]);

  useEffect(() => {
    void load();
  }, [load]);

  const remove = async (phoneId: string) => {
    setError(null);
    try {
      await api.removePhone(phoneId);
      setConfirming(null);
      setPhones((list) => (list ?? []).filter((p) => p.phone_id !== phoneId));
    } catch (e) {
      setError(errorMessage(e));
    }
  };

  return (
    <div aria-label="Paired phones">
      <h3>Paired phones</h3>
      {phones && phones.length === 0 && <p className="note">No phone is paired yet.</p>}
      <ul className="list">
        {(phones ?? []).map((p) => (
          <li key={p.phone_id} className="row">
            <span>{p.name}</span>
            <span className="note">
              paired {new Date(p.paired_at).toLocaleDateString()}
              {p.last_seen && `, last seen ${new Date(p.last_seen).toLocaleString()}`}
            </span>
            <PhoneRemote phone={p} onChanged={() => void load()} />
            {confirming === p.phone_id ? (
              <>
                <button type="button" className="danger" onClick={onPress(() => void remove(p.phone_id))}>
                  Remove {p.name}
                </button>
                <button type="button" onClick={() => setConfirming(null)}>
                  Keep
                </button>
              </>
            ) : (
              <button type="button" onClick={() => setConfirming(p.phone_id)}>
                Remove
              </button>
            )}
          </li>
        ))}
      </ul>
      <button type="button" onClick={() => void load()}>
        Refresh
      </button>
      {error && <p className="error">{error}</p>}
    </div>
  );
}

/**
 * Phone access: off until the person turns it on here, choosing which of
 * this PC's private network addresses the phones use. The server restarts
 * to listen there, and that waits while a printer is printing.
 */
export function PhoneAccessSetup({ access, onChanged }: { access: PhoneAccess; onChanged: () => void }) {
  const api = useApi();
  const [choice, setChoice] = useState(access.choices[0] ?? "");
  const [message, setMessage] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    if (!access.choices.includes(choice)) setChoice(access.choices[0] ?? "");
  }, [access.choices, choice]);
  const turnOn = async () => {
    setError(null);
    try {
      const change = await api.enablePhoneAccess(choice);
      setMessage(change.message);
      onChanged();
    } catch (e) {
      setError(errorMessage(e));
    }
  };
  if (access.choices.length === 0) {
    return <p className="note">This PC has no private network address, so phones cannot reach it yet.</p>;
  }
  return (
    <div>
      <p>Phones reach this PC on your local network only. Choose the address they use:</p>
      <div className="row">
        <select aria-label="Network address" value={choice} onChange={(e) => setChoice(e.target.value)}>
          {access.choices.map((c) => (
            <option key={c} value={c}>
              {c}
            </option>
          ))}
        </select>
        <button type="button" onClick={onPress(() => void turnOn())} disabled={!choice}>
          Turn on phone access
        </button>
      </div>
      {message && <p className="note">{message}</p>}
      {error && <p className="error">{error}</p>}
    </div>
  );
}

export function Phones({
  access,
  firewall,
  onChanged,
}: {
  access: PhoneAccess;
  /** Windows Firewall's rule for phones (ADR-0048): a note when it is not in place. */
  firewall?: FirewallView;
  onChanged: () => void;
}) {
  return (
    <section className="card" aria-label="Phones">
      <h2>Phones</h2>
      <PhonesFirewallNote view={firewall} />
      {access.on ? (
        <>
          <p className="note">Phone access is on at {access.address}.</p>
          <PairingCode />
          <PhoneList />
        </>
      ) : (
        <PhoneAccessSetup access={access} onChanged={onChanged} />
      )}
    </section>
  );
}
