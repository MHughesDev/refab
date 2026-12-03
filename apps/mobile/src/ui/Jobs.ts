// Jobs in the frame (app-ui.md): the menu's Jobs screen, every job grouped,
// and a printer page's Up next and Recent prints. Each reads `GET /v1/jobs`
// when it opens and on each frame refresh. A waiting job shows its approval
// card and an active or queued job its Cancel, both the human-only
// components placed by ID (local-cards.ts). Nothing here creates or starts a
// job: work starts in the chat. States are said in plain words.

import { useEffect, useState } from 'react';
import type { RefabA2uiSession } from '#a2ui';
import type { PrinterId } from '@refab/protocol';
import type { RefabClient } from '../api/client.ts';
import type { JobRecord } from '../api/pending.ts';
import { groupJobs, isFinal, printerJobs, recentPrints, routingNote, stateText } from '../status/frame.ts';
import { agoLabel } from '../status/strip.ts';
import { SPACE, useTheme } from '../theme/index.ts';
import { GroupLabel, h, usePlatform } from './kit.ts';
import { LocalCardView } from './local-cards.ts';

function timeOf(job: JobRecord, nowS: number): string | undefined {
  const at = job.updated_at ?? job.created_at;
  const ms = at ? Date.parse(at) : NaN;
  return Number.isFinite(ms) ? agoLabel(Math.floor(ms / 1000), nowS) : undefined;
}

/** One job: its name; printer (unless the row sits on its printer's page), state and time; its approval card or Cancel. */
export function JobRow({
  session,
  job,
  nowS,
  testID,
  showPrinter = true,
  showState = true,
  progressPct,
  index,
  last,
}: {
  session: RefabA2uiSession;
  job: JobRecord;
  nowS: number;
  testID: string;
  showPrinter?: boolean;
  /** False under a heading that already says it (`Up next`). */
  showState?: boolean;
  /** The printer's progress, for its running job. */
  progressPct?: number;
  /** Its place in the queue, shown before the name. */
  index?: number;
  last?: boolean;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s } = useTheme();
  const waiting = job.state === 'awaiting_approval' && job.approval_request_id;
  const state = progressPct !== undefined ? `${stateText(job.state)} ${Math.round(progressPct)}%` : stateText(job.state);
  const line = [
    showPrinter ? (job.printer_name ?? 'Removed printer') : undefined,
    showState ? state : undefined,
    isFinal(job.state) ? undefined : routingNote(job),
    timeOf(job, nowS),
  ]
    .filter(Boolean)
    .join(' · ');
  const cancel = !waiting && !isFinal(job.state) && job.state !== 'awaiting_approval';
  return h(
    P.View as never,
    { testID, style: { gap: SPACE.s, paddingVertical: SPACE.s, ...(last ? {} : { borderBottomWidth: 1, borderColor: s.hairline.backgroundColor }) } },
    h(
      P.View as never,
      { style: { ...s.inline, gap: SPACE.m, minHeight: 44 } },
      index !== undefined ? h(P.Text as never, { style: { ...s.secondary, width: 20 } }, String(index)) : null,
      h(
        P.View as never,
        { style: { flex: 1, gap: 2 } },
        h(P.Text as never, { style: s.body }, job.name),
        line ? h(P.Text as never, { testID: `${testID}:line`, style: s.meta }, line) : null,
      ),
      // The human-only Cancel, an × at the end of the row.
      cancel ? h(LocalCardView, { session, card: { component: 'CancelJobButton', jobId: job.job_id }, compact: true }) : null,
    ),
    waiting ? h(LocalCardView, { session, card: { component: 'ApprovalCard', approvalRequestId: job.approval_request_id as string } }) : null,
  );
}

/** `GET /v1/jobs` with a filter, read on open and again whenever `tick` changes. */
function useJobs(
  client: RefabClient,
  filter: { printerId?: PrinterId; activeOnly?: boolean },
  tick: number,
): { jobs: JobRecord[] | undefined; failed: string | undefined } {
  const [jobs, setJobs] = useState<JobRecord[] | undefined>(undefined);
  const [failed, setFailed] = useState<string | undefined>(undefined);
  const { printerId, activeOnly } = filter;
  useEffect(() => {
    let live = true;
    client.listJobs({ printerId, activeOnly }).then(
      list => {
        if (!live) return;
        setJobs(list);
        setFailed(undefined);
      },
      (e: unknown) => {
        if (live) setFailed(e instanceof Error && e.message ? e.message : 'The jobs could not be read.');
      },
    );
    return () => {
      live = false;
    };
  }, [client, printerId, activeOnly, tick]);
  return { jobs, failed };
}

/** The menu's Jobs: every job, newest first, grouped. */
export function JobsBody({
  client,
  session,
  tick,
  nowS,
}: {
  client: RefabClient;
  session: RefabA2uiSession;
  /** Changes on each frame refresh. */
  tick: number;
  nowS: number;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const { styles: s } = useTheme();
  const { jobs, failed } = useJobs(client, {}, tick);
  return h(
    P.View as never,
    { testID: 'jobs', style: { gap: SPACE.l } },
    failed ? h(P.Text as never, { testID: 'jobs:error', style: s.error }, failed) : null,
    jobs && jobs.length === 0 ? h(P.Text as never, { testID: 'jobs:none', style: s.muted }, 'No jobs yet. Ask the Assistant to print something.') : null,
    (jobs ? groupJobs(jobs) : []).map(g =>
      h(
        P.View as never,
        { key: g.id, testID: `jobs:group:${g.id}` },
        h(GroupLabel, { text: g.label }),
        g.jobs.map((j, i) => h(JobRow, { key: j.job_id, testID: `jobs:${j.job_id}`, session, job: j, nowS, last: i === g.jobs.length - 1 })),
      ),
    ),
  );
}

/**
 * A printer page's Up next: its running job when the page's status does not
 * already show it, then its queued jobs in order, each with its ×.
 */
export function PrinterJobs({
  client,
  session,
  printerId,
  progressPct,
  runningInStatus,
  tick,
  nowS,
}: {
  client: RefabClient;
  session: RefabA2uiSession;
  printerId: PrinterId;
  progressPct?: number;
  /** The job printing or paused is the page's status: its row would say it twice. */
  runningInStatus?: string;
  tick: number;
  nowS: number;
}): ReturnType<typeof h> | null {
  const { primitives: P } = usePlatform();
  const { styles: s } = useTheme();
  const { jobs, failed } = useJobs(client, { printerId, activeOnly: true }, tick);
  const base = `printer:${printerId}:jobs`;
  if (failed) return h(P.Text as never, { testID: `${base}:error`, style: s.error }, failed);
  if (!jobs) return null;
  // The filter is the server's; keep only this printer's in case it is ignored.
  const { running, queued } = printerJobs(jobs.filter(j => j.printer_id === printerId));
  const rows = [...running.filter(j => j.job_id !== runningInStatus), ...queued];
  if (rows.length === 0) return h(P.View as never, { testID: base }, h(GroupLabel, { text: 'Up next' }), h(P.Text as never, { testID: `${base}:none`, style: s.muted }, 'Nothing queued'));
  return h(
    P.View as never,
    { testID: base },
    h(GroupLabel, { text: 'Up next' }),
    rows.map((j, i) => {
      const isRunning = running.includes(j);
      return h(JobRow, {
        key: j.job_id,
        testID: `${base}:${j.job_id}`,
        session,
        job: j,
        nowS,
        showPrinter: false,
        showState: isRunning || j.state !== 'queued',
        progressPct: isRunning && (j.state === 'printing' || j.state === 'paused') ? progressPct : undefined,
        index: isRunning ? undefined : queued.indexOf(j) + 1,
        last: i === rows.length - 1,
      });
    }),
  );
}

/** A printer page's Recent prints: its last five finished jobs, with when. */
export function RecentPrints({ client, printerId, tick, nowS }: { client: RefabClient; printerId: PrinterId; tick: number; nowS: number }): ReturnType<typeof h> | null {
  const { primitives: P } = usePlatform();
  const { styles: s } = useTheme();
  const { jobs } = useJobs(client, { printerId }, tick);
  const recent = recentPrints((jobs ?? []).filter(j => j.printer_id === printerId));
  if (recent.length === 0) return null;
  const base = `printer:${printerId}:recent`;
  return h(
    P.View as never,
    { testID: base },
    h(GroupLabel, { text: 'Recent prints' }),
    recent.map((j, i) =>
      h(
        P.View as never,
        { key: j.job_id, testID: `${base}:${j.job_id}`, style: { ...s.inline, minHeight: 44, ...(i < recent.length - 1 ? { borderBottomWidth: 1, borderColor: s.hairline.backgroundColor } : {}) } },
        h(P.Text as never, { style: { ...s.body, flex: 1 }, numberOfLines: 1 }, j.name),
        h(P.Text as never, { testID: `${base}:${j.job_id}:line`, style: s.meta }, [stateText(j.state), timeOf(j, nowS)].filter(Boolean).join(' · ')),
      ),
    ),
  );
}
