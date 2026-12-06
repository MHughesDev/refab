// Home (desktop-app.md, "Pages"): what needs the person, every printer at a
// glance, today's activity and this PC.

import { useEffect, useMemo, useState } from "react";
import { chipOf, isFinal, leftLabel, printersNeedingYou, type ComputeFirewall, type JobRecord, type StripItem } from "@refab/client";
import type { FirewallView, Grant } from "../api";
import { useApi, useServer } from "../context";
import { useLive } from "../live";
import { StopButton } from "../components/Printers";
import type { ActivityRecord } from "../server";
import { bridgeWord, serverWord } from "../shell/Sidebar";
import { updateLine, useUpdate } from "../components/Updates";
import { FirewallFix, firewallLine } from "../components/Firewall";
import { Card, PageHeader, Progress, Status } from "../ui";
import { activityWhat, whenWord, whoWord } from "../words";
import { NeedsYourOk } from "./NeedsYou";
import { LooksRight } from "./AddPrinter";

/** The job running on a printer, if any. */
export function runningJob(jobs: readonly JobRecord[] | null, printerId: string): JobRecord | undefined {
  return (jobs ?? []).find(
    (j) => j.printer_id === printerId && ["delivering", "awaiting_bed_clear", "starting", "printing", "paused"].includes(j.state),
  );
}

/** `215° / 60°`, or `— / —`. */
export function tempsPair(item: StripItem): string {
  const t = (r?: { actual: number }) => (r ? `${r.actual}°` : "—");
  return `${t(item.nozzle)} / ${t(item.bed)}`;
}

export function PrinterCard({
  item,
  job,
  needsYou,
  onOpen,
  onEdit,
}: {
  item: StripItem;
  job?: JobRecord;
  needsYou: ReadonlySet<string>;
  onOpen: () => void;
  /** Opens the printer at `This printer` with its form open (`Looks right` without a known limit). */
  onEdit?: () => void;
}) {
  const chip = chipOf(item, needsYou);
  const left = leftLabel(item.etaS);
  return (
    <article className="printer-card" aria-label={item.name}>
      <button type="button" className="card-open" onClick={onOpen}>
        <span className="card-title">{item.name}</span>
        <Status mark={chip.mark} word={chip.word === "Needs you" ? "Needs you" : item.stateLabel} />
      </button>
      {job && !isFinal(job.state) && (
        <div className="card-job">
          <span>{job.name}</span>
          {item.progressPct !== undefined && (
            <>
              <Progress pct={item.progressPct} label={`${job.name} progress`} />
              <span className="muted small">
                {Math.round(item.progressPct)}%{left ? ` · ${left}` : ""}
                {item.layer !== undefined ? ` · Layer ${item.layer}` : ""}
              </span>
            </>
          )}
        </div>
      )}
      {!item.online && <div className="muted small">{item.lastSeenLabel}</div>}
      <div className="card-foot">
        <span className="muted small">Nozzle / bed</span>
        <span className="temps">{tempsPair(item)}</span>
        {item.active && <StopButton printerId={item.printerId} label="Stop" name={item.name} />}
      </div>
      <LooksRight printerId={item.printerId} onOpenPrinter={onEdit ?? onOpen} />
    </article>
  );
}

function Today({ printerName }: { printerName: (id: string) => string | undefined }) {
  const server = useServer();
  const api = useApi();
  const live = useLive();
  const [entries, setEntries] = useState<ActivityRecord[] | null>(null);
  const [error, setError] = useState(false);
  const [grants, setGrants] = useState<Grant[]>([]);
  const up = live.status?.server.state === "running";
  useEffect(() => {
    if (!up) return;
    let gone = false;
    server.listActivity(8).then(
      (a) => {
        if (!gone) {
          setEntries(a);
          setError(false);
        }
      },
      () => !gone && setError(true),
    );
    return () => {
      gone = true;
    };
  }, [server, up, live.eventSeq]);
  useEffect(() => {
    if (!up) return;
    api.grants().then(setGrants, () => {});
  }, [api, up]);
  const names = useMemo(
    () => ({
      phones: new Map((live.phones ?? []).map((p) => [p.phone_id, p.name])),
      agents: new Map(grants.map((g) => [g.agent_id, { name: g.name, kind: g.kind }])),
    }),
    [live.phones, grants],
  );
  return (
    <Card title="Today" label="Today">
      {error && <p className="muted">The activity could not be read just now.</p>}
      {entries && entries.length === 0 && <p className="muted">Nothing yet today.</p>}
      {entries && entries.length > 0 && (
        <table className="table compact">
          <tbody>
            {entries.map((e) => (
              <tr key={e.activity_id}>
                <td className="muted nowrap">{whenWord(e.at * 1000, live.now)}</td>
                <td className="nowrap">{whoWord(e, names)}</td>
                <td>{activityWhat(e, printerName)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </Card>
  );
}

/**
 * This PC's firewall line (desktop-app.md, "As built (G-06)"): the tray's
 * own read, and while that has not answered for the phones' rule, what the
 * server's compute status read (`firewall`). Never a rule name or a code.
 */
export function thisPcFirewallLine(view: FirewallView | undefined, server: ComputeFirewall | undefined): string {
  if (view?.checked && view.public_network) return firewallLine(view);
  const trayKnows = !!view && view.checked && view.phones !== "unchecked";
  if (!trayKnows && server === "ok") return "Rule for phones in place";
  if (!trayKnows && server === "missing") return "Rule for phones missing: phones can't connect";
  return firewallLine(view);
}

/** The server's read of the phones' firewall rule (`GET /v1/compute`, read-only); undefined until it answers. */
function useServerFirewall(): ComputeFirewall | undefined {
  const server = useServer();
  const [firewall, setFirewall] = useState<ComputeFirewall | undefined>(undefined);
  useEffect(() => {
    let gone = false;
    server.getCompute().then(
      (c) => !gone && setFirewall(c.firewall),
      () => undefined,
    );
    return () => {
      gone = true;
    };
  }, [server]);
  return firewall;
}

function ThisPc() {
  const live = useLive();
  const serverFirewall = useServerFirewall();
  const s = serverWord(live.status?.server);
  const b = bridgeWord(live.status?.bridge);
  const phones = live.phones ?? [];
  const update = useUpdate();
  const seen = phones
    .filter((p) => p.last_seen)
    .sort((p, q) => Date.parse(q.last_seen!) - Date.parse(p.last_seen!))[0];
  const access = live.status?.phone_access;
  const firewall = live.status?.firewall;
  return (
    <Card title="This PC" label="This PC">
      <dl className="facts">
        <dt>Server</dt>
        <dd>
          <Status mark={s.mark} word={s.word} />
        </dd>
        <dt>Bridge</dt>
        <dd>
          <Status mark={b.mark} word={b.word} />
        </dd>
        <dt>Phone access</dt>
        <dd>{access ? (access.on ? "On" : "Off") : "—"}</dd>
        <dt>Phones</dt>
        <dd>
          {phones.length === 0
            ? "None paired"
            : seen
              ? `${seen.name} · seen ${whenWord(Date.parse(seen.last_seen!), live.now)}`
              : `${phones.length} paired`}
        </dd>
        <dt>Updates</dt>
        <dd>{updateLine(update, live.status?.version) || "Not checked"}</dd>
        <dt>Firewall</dt>
        <dd data-testid="this-pc-firewall">
          {thisPcFirewallLine(firewall, serverFirewall)}
          {firewall && <FirewallFix view={firewall} />}
        </dd>
      </dl>
    </Card>
  );
}

export function Home({ onOpenPrinter, onSetUp }: { onOpenPrinter: (printerId: string, edit?: boolean) => void; onSetUp?: () => void }) {
  const live = useLive();
  const items = live.frame?.items ?? [];
  const jobs = live.frame?.jobs ?? null;
  const needsYou = printersNeedingYou(jobs);
  const printerName = (id: string) => items.find((i) => i.printerId === id)?.name;
  return (
    <>
      <PageHeader
        title="Home"
        actions={
          onSetUp && (
            <button type="button" className="outlined" onClick={onSetUp}>
              Set up
            </button>
          )
        }
      />
      <div className="home-grid">
        <div className="home-main">
          <NeedsYourOk />
          <section aria-label="Printers" className="cards">
            {live.frame && items.length === 0 && <p className="muted">No printers yet. Add one from Printers.</p>}
            {items.map((item) => (
              <PrinterCard
                key={item.printerId}
                item={item}
                job={runningJob(jobs, item.printerId)}
                needsYou={needsYou}
                onOpen={() => onOpenPrinter(item.printerId)}
                onEdit={() => onOpenPrinter(item.printerId, true)}
              />
            ))}
          </section>
        </div>
        <div className="home-side">
          <Today printerName={printerName} />
          <ThisPc />
        </div>
      </div>
    </>
  );
}
