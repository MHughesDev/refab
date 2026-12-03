// Activity (desktop-app.md, "Activity"; W-04): the activity log, newest
// first, with filters by who, printer and date, and `Export CSV…`. It reads
// `GET /v1/activity` (a person only; jobs-api.md, "Activity"), which never
// holds a secret. Who and what are put in words: no ID is shown.

import { useCallback, useEffect, useMemo, useState } from "react";
import { errorMessage, type ActivityFilter, type Grant } from "../api";
import { useApi, useServer } from "../context";
import { useLive } from "../live";
import { onPress } from "../press";
import type { ActivityQuery, ActivityRecord } from "../server";
import { PageHeader, Result } from "../ui";
import { activityWhat, clock, whoWord } from "../words";

/** The `Who` choices: everyone, you (anywhere), you at the PC, agents, this PC, Refab. */
export const WHO_CHOICES = [
  { value: "", label: "Everyone" },
  { value: "person", label: "You" },
  { value: "tray", label: "You at the PC" },
  { value: "agent", label: "Agents and the Assistant" },
  { value: "bridge", label: "This PC" },
  { value: "system", label: "Refab" },
] as const;

/** A `yyyy-mm-dd` date input as the start (or the end) of that day, in RFC 3339. */
export function dayBound(day: string, end: boolean): string | undefined {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(day)) return undefined;
  const d = new Date(`${day}T00:00:00`);
  if (end) d.setDate(d.getDate() + 1);
  return d.toISOString().replace(/\.\d{3}Z$/, "Z");
}

/** The filters as the route and `export_activity` take them. */
export function activityFilter(who: string, printerId: string, from: string, to: string): ActivityFilter {
  return {
    actor: who || undefined,
    printer_id: printerId || undefined,
    since: from ? dayBound(from, false) : undefined,
    until: to ? dayBound(to, true) : undefined,
  };
}

function dayOf(at: number): string {
  return new Date(at * 1000).toLocaleDateString([], { weekday: "short", day: "numeric", month: "short" });
}

export function ActivityPage() {
  const tray = useApi();
  const server = useServer();
  const live = useLive();
  const [who, setWho] = useState("");
  const [printerId, setPrinterId] = useState("");
  const [from, setFrom] = useState("");
  const [to, setTo] = useState("");
  const [entries, setEntries] = useState<ActivityRecord[] | null>(null);
  const [next, setNext] = useState<string | null>(null);
  const [grants, setGrants] = useState<Grant[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [exported, setExported] = useState<{ ok: boolean; text: string } | null>(null);

  const filter = useMemo(() => activityFilter(who, printerId, from, to), [who, printerId, from, to]);

  const load = useCallback(
    async (before?: string) => {
      try {
        const q: ActivityQuery = { limit: 100, before, ...filter };
        const page = await server.activityPage(q);
        setEntries((old) => (before ? [...(old ?? []), ...page.activity] : page.activity));
        setNext(page.next_before);
        setError(null);
      } catch (e) {
        setError(errorMessage(e));
      }
    },
    [server, filter],
  );
  useEffect(() => {
    void load();
  }, [load, live.eventSeq]);
  useEffect(() => {
    tray.grants().then(setGrants, () => setGrants([]));
  }, [tray]);

  const names = useMemo(
    () => ({
      phones: new Map((live.phones ?? []).map((p) => [p.phone_id, p.name])),
      agents: new Map(grants.map((g) => [g.agent_id, { name: g.name, kind: g.kind }])),
    }),
    [live.phones, grants],
  );
  const items = live.frame?.items ?? [];
  const printerName = (id: string) => items.find((i) => i.printerId === id)?.name;

  const exportCsv = async () => {
    setExported(null);
    try {
      const n = await tray.exportActivity(filter);
      if (n !== null) setExported({ ok: true, text: n === 1 ? "Saved 1 entry." : `Saved ${n} entries.` });
    } catch (e) {
      setExported({ ok: false, text: errorMessage(e) });
    }
  };

  let lastDay = "";
  return (
    <>
      <PageHeader
        title="Activity"
        actions={
          <button type="button" className="outlined" onClick={onPress(() => void exportCsv())}>
            Export CSV…
          </button>
        }
      />
      <div className="row" role="group" aria-label="Filters">
        <select aria-label="Who" value={who} onChange={(e) => setWho(e.target.value)}>
          {WHO_CHOICES.map((c) => (
            <option key={c.value} value={c.value}>
              {c.label}
            </option>
          ))}
        </select>
        <select aria-label="Printer" value={printerId} onChange={(e) => setPrinterId(e.target.value)}>
          <option value="">Every printer</option>
          {items.map((p) => (
            <option key={p.printerId} value={p.printerId}>
              {p.name}
            </option>
          ))}
        </select>
        <label>
          From <input type="date" value={from} onChange={(e) => setFrom(e.target.value)} />
        </label>
        <label>
          To <input type="date" value={to} onChange={(e) => setTo(e.target.value)} />
        </label>
      </div>
      <Result result={exported} />
      {error && <p className="error">{error}</p>}
      {entries && entries.length === 0 && <p className="muted">Nothing here.</p>}
      {entries && entries.length > 0 && (
        <table className="table" aria-label="Activity">
          <thead>
            <tr>
              <th scope="col">Time</th>
              <th scope="col">Who</th>
              <th scope="col">What</th>
            </tr>
          </thead>
          <tbody>
            {entries.map((e) => {
              const day = dayOf(e.at);
              const showDay = day !== lastDay;
              lastDay = day;
              return (
                <tr key={e.activity_id}>
                  <td className="nowrap muted">
                    {showDay ? `${day} ` : ""}
                    {clock(e.at) ?? ""}
                  </td>
                  <td>{whoWord(e, names)}</td>
                  <td>{activityWhat(e, printerName)}</td>
                </tr>
              );
            })}
          </tbody>
        </table>
      )}
      {next && (
        <button type="button" className="outlined" onClick={() => void load(next)}>
          Show older
        </button>
      )}
    </>
  );
}
