import { useState } from "react";
import { errorMessage, type ServerStatus, type TrayStatus } from "../api";
import { useApi } from "../context";
import { onPress } from "../press";
import { bridgeWord } from "../shell/Sidebar";

export function serverText(server: ServerStatus): string {
  switch (server.state) {
    case "starting":
      return "Starting…";
    case "running":
      return "Running";
    case "restarting": {
      const seconds = Math.max(1, Math.round(server.retry_in_ms / 1000));
      return `Restarting (attempt ${server.attempt}, next try in ${seconds} s): ${server.reason}`;
    }
    case "stopping":
      return "Stopping…";
    case "stopped":
      return "Stopped";
    case "failed":
      return `Stopped: ${server.reason}`;
  }
}

/** The status strip: the server, the bridge, waiting changes. */
export function Status({ status, onChanged }: { status: TrayStatus | null; onChanged: () => void }) {
  const api = useApi();
  const [pairing, setPairing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  if (!status) return <section className="card">Loading…</section>;
  const { server, bridge } = status;
  const pair = async () => {
    setPairing(true);
    setError(null);
    try {
      await api.pairBridge();
      onChanged();
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setPairing(false);
    }
  };
  return (
    <section className="card" aria-label="Status">
      <h2>Status</h2>
      <p>
        <strong>Server:</strong>{" "}
        <span className={`state state-${server.state}`} data-testid="server-state">
          {serverText(server)}
        </span>
      </p>
      {server.waiting_for_prints && <p className="note">{server.waiting_for_prints}</p>}
      <p>
        <strong>Bridge:</strong> {bridgeWord(bridge).word}
        {bridge.message && <span className="note"> {bridge.message}</span>}
      </p>
      {!bridge.paired && (
        <button type="button" onClick={onPress(pair)} disabled={pairing || server.state !== "running"}>
          Pair the bridge
        </button>
      )}
      {status.update_waiting && <p className="note">{status.update_waiting}</p>}
      {error && <p className="error">{error}</p>}
    </section>
  );
}
