import { useCallback, useEffect, useState } from "react";
import type { PrinterRow, TrayNotification, TrayStatus } from "./api";
import { useApi } from "./context";
import { Grants } from "./components/Grants";
import { Phones } from "./components/Phones";
import { Printers } from "./components/Printers";
import { KillSwitch, ModelApiKey, TraySettings } from "./components/Settings";
import { Status } from "./components/Status";

/** How often the window asks the tray for its status. */
export const POLL_MS = 2000;

export function App() {
  const api = useApi();
  const [status, setStatus] = useState<TrayStatus | null>(null);
  const [printers, setPrinters] = useState<PrinterRow[]>([]);
  const [notes, setNotes] = useState<TrayNotification[]>([]);

  const refresh = useCallback(async () => {
    try {
      setStatus(await api.status());
      setPrinters(await api.printers());
    } catch {
      // The next poll tries again; the status strip keeps the last answer.
    }
  }, [api]);

  useEffect(() => {
    void refresh();
    const timer = setInterval(() => void refresh(), POLL_MS);
    return () => clearInterval(timer);
  }, [refresh]);

  useEffect(() => {
    let stop: (() => void) | null = null;
    let gone = false;
    api
      .onNotification((n) => setNotes((list) => [n, ...list].slice(0, 5)))
      .then(
        (unlisten) => {
          if (gone) unlisten();
          else stop = unlisten;
        },
        () => {},
      );
    return () => {
      gone = true;
      stop?.();
    };
  }, [api]);

  const serverUp = status?.server.state === "running";
  return (
    <main>
      <header>
        <h1>Refab</h1>
      </header>
      {notes.length > 0 && (
        <ul className="notes" aria-label="Notifications">
          {notes.map((n, i) => (
            <li key={i}>
              <strong>{n.title}</strong> {n.body}
            </li>
          ))}
        </ul>
      )}
      <Status status={status} onChanged={() => void refresh()} />
      <Printers printers={printers} />
      {status && serverUp && <Phones access={status.phone_access} onChanged={() => void refresh()} />}
      {serverUp && <Grants />}
      <KillSwitch />
      {serverUp && <ModelApiKey />}
      <TraySettings />
    </main>
  );
}
