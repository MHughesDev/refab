// The sidebar (desktop-app.md, "Layout"): the wordmark, the pages with
// their counts, the PC panel and `Stop everything`, always visible.

import { useState } from "react";
import { jobsCount, type StatusMark } from "@refab/client";
import type { IconName } from "@refab/client";
import type { BridgeStatus, ServerStatus, TrayStatus } from "../api";
import { useServer } from "../context";
import { useLive } from "../live";
import { onPress } from "../press";
import { Icon, Mark, Result } from "../ui";
import { updateLine, useUpdate } from "../components/Updates";

export type PageId = "home" | "printers" | "jobs" | "projects" | "assistant" | "connections" | "activity" | "settings";

export const PAGES: readonly { id: PageId; label: string; icon: IconName }[] = [
  { id: "home", label: "Home", icon: "home" },
  { id: "printers", label: "Printers", icon: "printer" },
  { id: "jobs", label: "Jobs", icon: "list" },
  { id: "projects", label: "Projects", icon: "folder" },
  { id: "assistant", label: "Assistant", icon: "chat" },
  { id: "connections", label: "Phones & agents", icon: "share" },
  { id: "activity", label: "Activity", icon: "file" },
  { id: "settings", label: "Settings", icon: "settings" },
];

export function serverWord(server: ServerStatus | undefined): { word: string; mark: StatusMark } {
  switch (server?.state) {
    case "running":
      return { word: "Running", mark: "ready" };
    case "starting":
      return { word: "Starting", mark: "busy" };
    case "restarting":
      return { word: "Restarting", mark: "needs_you" };
    case "stopping":
      return { word: "Stopping", mark: "busy" };
    case undefined:
      return { word: "Checking", mark: "offline" };
    default:
      return { word: "Stopped", mark: "needs_you" };
  }
}

export function bridgeWord(bridge: BridgeStatus | undefined): { word: string; mark: StatusMark } {
  if (!bridge) return { word: "Checking", mark: "offline" };
  if (!bridge.paired) return { word: "Not paired", mark: "needs_you" };
  if (bridge.link === "connected") return { word: "Connected", mark: "ready" };
  if (bridge.link === "revoked") return { word: "Needs pairing", mark: "needs_you" };
  return { word: "Connecting", mark: "busy" };
}

export function updateWord(status: TrayStatus | null): string {
  const version = status?.version ? `v${status.version}` : "";
  return [status?.update_waiting ? "Update waiting" : "Up to date", version].filter(Boolean).join(" · ");
}

/** The kill switch, red, on every page; `Kill switch on` and `Release` while engaged. */
export function StopEverything() {
  const server = useServer();
  const live = useLive();
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);
  const engaged = live.frame?.killSwitch?.engaged === true;
  const run = (call: () => Promise<unknown>, done: string) => {
    setBusy(true);
    setResult(null);
    call()
      .then(
        () => setResult({ ok: true, text: done }),
        (e: unknown) => setResult({ ok: false, text: e instanceof Error ? e.message : "That did not go through." }),
      )
      .finally(() => {
        setBusy(false);
        live.refresh();
      });
  };
  return (
    <div className="stop-everything">
      {engaged ? (
        <>
          <div className="kill-on" role="status">
            <Icon name="stop" /> Kill switch on
          </div>
          <button
            type="button"
            className="outlined"
            disabled={busy}
            onClick={onPress(() => run(() => server.releaseKillSwitch(), "Released. Agents can work again."))}
          >
            Release
          </button>
        </>
      ) : (
        <>
          <button
            type="button"
            className="danger wide"
            disabled={busy}
            onClick={onPress(() => run(() => server.engageKillSwitch(), "Everything stopped."))}
          >
            <Icon name="stop" /> Stop everything
          </button>
          <p className="muted small">Stops all printers, pauses agents and turns Reach from anywhere off</p>
        </>
      )}
      <Result result={result} />
    </div>
  );
}

export function Sidebar({ current, onGo }: { current: PageId; onGo: (page: PageId) => void }) {
  const live = useLive();
  const items = live.frame?.items ?? [];
  const jobs = jobsCount(live.frame?.jobs ?? null);
  const phones = live.phones?.length;
  const count = (id: PageId): { text?: string; badge?: number } => {
    switch (id) {
      case "printers":
        return live.frame ? { text: String(items.length) } : {};
      case "jobs":
        return jobs.badge > 0 ? { text: `${jobs.badge} waiting`, badge: jobs.badge } : {};
      case "connections":
        return phones !== undefined ? { text: phones === 1 ? "1 phone" : `${phones} phones` } : {};
      default:
        return {};
    }
  };
  const update = useUpdate();
  const s = serverWord(live.status?.server);
  const b = bridgeWord(live.status?.bridge);
  return (
    <aside className="sidebar">
      <div className="wordmark">Refab</div>
      <nav aria-label="Pages">
        <ul>
          {PAGES.map((p, i) => {
            const c = count(p.id);
            return (
              <li key={p.id}>
                <button
                  type="button"
                  className={`nav-item${current === p.id ? " active" : ""}`}
                  aria-current={current === p.id ? "page" : undefined}
                  title={`${p.label} (Ctrl+${i + 1})`}
                  onClick={() => onGo(p.id)}
                >
                  <Icon name={p.icon} />
                  <span className="nav-label">{p.label}</span>
                  {c.badge ? (
                    <span className="badge" aria-label={`${c.text}`}>
                      {c.badge}
                    </span>
                  ) : (
                    c.text && <span className="nav-count">{c.text}</span>
                  )}
                </button>
              </li>
            );
          })}
        </ul>
      </nav>
      <div className="sidebar-foot">
        <div className="pc-panel" aria-label="This PC">
          <div className="pc-line">
            <Mark mark={s.mark} />
            <span>Server · {s.word}</span>
          </div>
          <div className="pc-line">
            <Mark mark={b.mark} />
            <span>Bridge · {b.word}</span>
          </div>
          <div className="muted small">{updateLine(update, live.status?.version)}</div>
        </div>
        <StopEverything />
      </div>
    </aside>
  );
}
