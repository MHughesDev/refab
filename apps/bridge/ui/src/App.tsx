// The window (desktop-app.md): the sidebar and one page at a time. Every
// page reads the same live data (live.ts). Keyboard: Ctrl+1…8 go to the
// pages, Ctrl+K finds a printer or a job, Esc closes a panel. No shortcut
// ever acts on a printer or a job.

import { useEffect, useRef, useState, type ReactNode } from "react";
import type { TrayNotification } from "./api";
import { useApi, useServer } from "./context";
import { LiveContext, staleFor, useLive, useLiveSource } from "./live";
import { AssistantPage } from "./assistant/AssistantPage";
import { ActivityPage } from "./pages/Activity";
import { JobsPage } from "./pages/Jobs";
import { ConnectionsPage, SettingsPage } from "./pages/Other";
import { Home } from "./pages/Home";
import { PrinterPage } from "./pages/Printer";
import { PrintersPage } from "./pages/Printers";
import { ProjectPage } from "./projects/ProjectPage";
import { ProjectsPage } from "./projects/ProjectsPage";
import { QuitDialog } from "./shell/QuitDialog";
import { Welcome } from "./components/Welcome";
import { PAGES, Sidebar, type PageId } from "./shell/Sidebar";
import { applyTheme, readThemeChoice } from "./theme";
import { Panel } from "./ui";

/** Where the window is: a page, or a printer's page. */
export type Place = { page: PageId; printerId?: string; edit?: boolean; projectId?: string };

/** The page for Ctrl+<digit>, if any. */
export function pageForKey(e: Pick<KeyboardEvent, "ctrlKey" | "metaKey" | "altKey" | "key">): PageId | null {
  if (!(e.ctrlKey || e.metaKey) || e.altKey) return null;
  const n = Number(e.key);
  if (!Number.isInteger(n) || n < 1 || n > PAGES.length) return null;
  return PAGES[n - 1]!.id;
}

function Find({ onClose, onGo }: { onClose: () => void; onGo: (place: Place) => void }) {
  const live = useLive();
  const [q, setQ] = useState("");
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => input.current?.focus(), []);
  const query = q.trim().toLowerCase();
  const printers = (live.frame?.items ?? []).filter((i) => !query || i.name.toLowerCase().includes(query));
  const jobs = (live.frame?.jobs ?? []).filter((j) => !query || j.name.toLowerCase().includes(query));
  return (
    <Panel title="Find" onClose={onClose}>
      <label htmlFor="find" className="sr-only">
        Find a printer or a job
      </label>
      <input id="find" ref={input} value={q} onChange={(e) => setQ(e.target.value)} placeholder="A printer or a job" autoComplete="off" />
      <ul className="find-results" aria-label="Results">
        {printers.map((p) => (
          <li key={p.printerId}>
            <button type="button" className="found-row" onClick={() => onGo({ page: "printers", printerId: p.printerId })}>
              <strong>{p.name}</strong>
              <span className="muted small">Printer</span>
            </button>
          </li>
        ))}
        {jobs.map((j) => (
          <li key={j.job_id}>
            <button
              type="button"
              className="found-row"
              onClick={() => onGo(j.printer_id ? { page: "printers", printerId: j.printer_id } : { page: "jobs" })}
            >
              <strong>{j.name}</strong>
              <span className="muted small">{j.printer_name ? `Job on ${j.printer_name}` : "Job"}</span>
            </button>
          </li>
        ))}
        {printers.length + jobs.length === 0 && <li className="muted">Nothing found.</li>}
      </ul>
    </Panel>
  );
}

export function App() {
  const api = useApi();
  const server = useServer();
  const live = useLiveSource(api, server);
  const [place, setPlace] = useState<Place>({ page: "home" });
  const [finding, setFinding] = useState(false);
  /** The welcome screen (W-09): at the first run, and from Home's `Set up`. */
  const [welcome, setWelcome] = useState(false);
  const firstRunSeen = useRef(false);
  const [notes, setNotes] = useState<TrayNotification[]>([]);
  const main = useRef<HTMLElement>(null);

  useEffect(() => {
    applyTheme(readThemeChoice());
    let media: MediaQueryList | null = null;
    try {
      media = window.matchMedia("(prefers-color-scheme: dark)");
    } catch {
      media = null;
    }
    const follow = () => applyTheme(readThemeChoice());
    media?.addEventListener?.("change", follow);
    return () => media?.removeEventListener?.("change", follow);
  }, []);

  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      const page = pageForKey(e);
      if (page) {
        e.preventDefault();
        setPlace({ page });
        return;
      }
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setFinding(true);
      }
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, []);

  useEffect(() => {
    main.current?.scrollTo?.(0, 0);
  }, [place, welcome]);

  // The first run opens on the welcome screen, once (desktop-app.md, "First run").
  const firstRun = live.status?.first_run === true;
  useEffect(() => {
    if (firstRun && !firstRunSeen.current) {
      firstRunSeen.current = true;
      setWelcome(true);
    }
  }, [firstRun]);

  useEffect(() => {
    let stop: (() => void) | null = null;
    let gone = false;
    api
      .onNotification((n) => setNotes((list) => [n, ...list].slice(0, 3)))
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

  const stale = staleFor(live);
  const go = (page: PageId) => {
    setWelcome(false);
    setPlace({ page });
  };
  const openPrinter = (printerId: string, edit?: boolean) => {
    setWelcome(false);
    setPlace({ page: "printers", printerId, edit });
  };

  const page = ((): ReactNode => {
    switch (place.page) {
      case "home":
        return <Home onOpenPrinter={openPrinter} onSetUp={() => setWelcome(true)} />;
      case "printers":
        return place.printerId ? (
          <PrinterPage
            key={place.printerId}
            printerId={place.printerId}
            editFirst={place.edit}
            onBack={() => go("printers")}
            onRemoved={() => go("printers")}
          />
        ) : (
          <PrintersPage onOpenPrinter={openPrinter} />
        );
      case "jobs":
        return <JobsPage />;
      case "projects":
        return place.projectId ? (
          <ProjectPage key={place.projectId} projectId={place.projectId} onBack={() => go("projects")} onGone={() => go("projects")} />
        ) : (
          <ProjectsPage onOpen={(projectId) => setPlace({ page: "projects", projectId })} />
        );
      case "assistant":
        return <AssistantPage onGo={go} onOpenPrinter={openPrinter} />;
      case "activity":
        return <ActivityPage />;
      case "connections":
        return <ConnectionsPage />;
      case "settings":
        return <SettingsPage onGo={go} onOpenPrinter={(printerId) => openPrinter(printerId)} />;
    }
  })();

  return (
    <LiveContext.Provider value={live}>
      <div className="app">
        <Sidebar current={place.page} onGo={go} />
        <main className="main" ref={main}>
          {live.status && live.status.server.state !== "running" && (
            <div className="banner" role="status">
              The Refab server on this PC is not running right now. Stop and the printers' own controls still work; the rest comes back when it does.
            </div>
          )}
          {stale !== null && live.status?.server.state === "running" && (
            <div className="stale" role="status">
              Not updated for {stale} s
            </div>
          )}
          {welcome ? (
            <Welcome
              onOpenPrinter={openPrinter}
              onDone={() => {
                setWelcome(false);
                setPlace({ page: "home" });
                live.refresh();
              }}
            />
          ) : (
            page
          )}
        </main>
      </div>
      {notes.length > 0 && (
        <ul className="toasts" aria-label="Notifications">
          {notes.map((n, i) => (
            <li key={`${i}-${n.title}`}>
              <strong>{n.title}</strong> {n.body}
              <button type="button" className="icon-button" aria-label="Dismiss" onClick={() => setNotes((l) => l.filter((x) => x !== n))}>
                ×
              </button>
            </li>
          ))}
        </ul>
      )}
      {finding && (
        <Find
          onClose={() => setFinding(false)}
          onGo={(p) => {
            setFinding(false);
            setPlace(p);
          }}
        />
      )}
      <QuitDialog />
    </LiveContext.Provider>
  );
}
