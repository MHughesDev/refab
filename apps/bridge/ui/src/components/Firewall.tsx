// Refab's Windows Firewall rules (ADR-0048; desktop-app.md, Home › This
// PC): the line that says whether phones can connect and whether designs
// and scans can run, and `Fix`, which runs the rules' `add` through
// Windows' administrator prompt. `Fix` is the tray's own command, sent only
// with the press of its own button.

import { useState } from "react";
import { errorMessage, type FirewallView } from "../api";
import { useApi } from "../context";
import { useLive } from "../live";
import { onPress } from "../press";

/** Whether a group's rules are there but not in place (missing or wrong). */
function broken(state: FirewallView["phones"]): boolean {
  return state === "missing" || state === "wrong";
}

/** What to do about a Public network: only the person can change it, in Windows. */
export const PUBLIC_NETWORK_HINT = "In Windows Settings › Network & internet, open this network and choose Private.";

/** The firewall in words, for Home › This PC. Never a rule name or a state code. */
export function firewallLine(view: FirewallView | undefined): string {
  if (!view || !view.checked) return "Checking…";
  if (view.fixing) return "Waiting for Windows' administrator prompt…";
  // The rule for phones is for Private networks only: on a Public one,
  // "Rules in place" would be true and useless (desktop-app.md).
  if (view.public_network) {
    return broken(view.workers) ? "Network is Public: phones can't connect, and designs and scans are off" : "Network is Public: phones can't connect";
  }
  if (view.phones === "in_place" && view.workers === "in_place") return "Rules in place";
  const phones = broken(view.phones);
  const workers = broken(view.workers);
  if (phones && workers) return "Rules missing: phones can't connect, and designs and scans are off";
  if (phones) return "Rule for phones missing: phones can't connect";
  if (workers) return "Workers' rules missing: designs and scans are off";
  return view.can_fix ? "Could not be checked" : "Not checked on this system";
}

/** Whether `Fix` is offered: something is missing or wrong, and this PC can fix it. */
export function needsFix(view: FirewallView | undefined): boolean {
  return !!view && view.checked && view.can_fix && (broken(view.phones) || broken(view.workers));
}

/** `Fix`: Windows' administrator prompt, then the rules read again. */
export function FirewallFix({ view }: { view: FirewallView }) {
  const api = useApi();
  const live = useLive();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [message, setMessage] = useState<string | null>(null);
  const fix = async () => {
    setError(null);
    setMessage(null);
    setBusy(true);
    try {
      const after = await api.fixFirewall();
      setMessage(after.message);
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setBusy(false);
      live.refresh();
    }
  };
  const shown = message ?? view.message;
  return (
    <>
      {view.checked && view.public_network && <p className="muted small">{PUBLIC_NETWORK_HINT}</p>}
      {needsFix(view) && (
        <button type="button" className="small" disabled={busy || view.fixing} onClick={onPress(() => void fix())}>
          Fix
        </button>
      )}
      {shown && <p className="muted small">{shown}</p>}
      {error && <p className="error small">{error}</p>}
    </>
  );
}

/** The pairing panel's note when Windows Firewall keeps phones out. */
export function PhonesFirewallNote({ view }: { view: FirewallView | undefined }) {
  if (!view || !view.checked) return null;
  if (view.public_network) {
    return (
      <div className="note" role="note" aria-label="Phones can't connect">
        <p>Phones can't connect to this PC yet: Windows calls this network Public, and Refab lets phones in on Private networks only.</p>
        <p>{PUBLIC_NETWORK_HINT}</p>
      </div>
    );
  }
  if (!broken(view.phones)) return null;
  return (
    <div className="note" role="note" aria-label="Phones can't connect">
      <p>
        Phones can't connect to this PC yet: Windows Firewall has no rule that lets them in on your private network.
        Press Fix and allow Windows' administrator prompt, or run the Refab installer again and allow it there.
      </p>
      <p>If a phone still can't connect, make sure Windows calls this network Private, not Public.</p>
      <FirewallFix view={view} />
    </div>
  );
}
