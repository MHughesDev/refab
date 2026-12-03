// Jobs in the frame (app-ui.md): the menu's Jobs screen, every job grouped,
// and a printer sheet's running and queued jobs. Both read `GET /v1/jobs`
// when they open and on each frame refresh. A waiting job shows its
// approval card and an active or queued job its Cancel, both the
// human-only components placed by ID (local-cards.ts). Nothing here creates
// or starts a job: work starts in the chat.

import { useEffect, useState } from 'react';
import type { RefabA2uiSession } from '#a2ui';
import type { PrinterId } from '@refab/protocol';
import type { RefabClient } from '../api/client.ts';
import type { JobRecord } from '../api/pending.ts';
import { groupJobs, isFinal, printerJobs, stateText } from '../status/frame.ts';
import { agoLabel } from '../status/strip.ts';
import { h, styles, usePlatform } from './kit.ts';
import { LocalCardView } from './local-cards.ts';

function timeOf(job: JobRecord, nowS: number): string | undefined {
  const at = job.updated_at ?? job.created_at;
  const ms = at ? Date.parse(at) : NaN;
  return Number.isFinite(ms) ? agoLabel(Math.floor(ms / 1000), nowS) : undefined;
}

/** One job: its name; printer (unless the row sits on its printer's sheet), state and time; its approval card or Cancel. */
export function JobRow({
  session,
  job,
  nowS,
  testID,
  showPrinter = true,
  progressPct,
}: {
  session: RefabA2uiSession;
  job: JobRecord;
  nowS: number;
  testID: string;
  showPrinter?: boolean;
  /** The printer's progress, for its running job. */
  progressPct?: number;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const waiting = job.state === 'awaiting_approval' && job.approval_request_id;
  const state = progressPct !== undefined ? `${stateText(job.state)} ${Math.round(progressPct)}%` : stateText(job.state);
  const line = [showPrinter ? (job.printer_name ?? 'Removed printer') : undefined, state, timeOf(job, nowS)].filter(Boolean).join(' · ');
  return h(
    P.View as never,
    { testID, style: styles.section },
    h(P.Text as never, { style: styles.strong }, job.name),
    h(P.Text as never, { testID: `${testID}:line`, style: styles.detail }, line),
    waiting
      ? h(LocalCardView, { session, card: { component: 'ApprovalCard', approvalRequestId: job.approval_request_id as string } })
      : !isFinal(job.state) && job.state !== 'awaiting_approval'
        ? h(LocalCardView, { session, card: { component: 'CancelJobButton', jobId: job.job_id } })
        : null,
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
  const { jobs, failed } = useJobs(client, {}, tick);
  return h(
    P.View as never,
    { testID: 'jobs', style: { gap: 12 } },
    failed ? h(P.Text as never, { testID: 'jobs:error', style: styles.error }, failed) : null,
    jobs && jobs.length === 0 ? h(P.Text as never, { testID: 'jobs:none', style: styles.detail }, 'No jobs yet.') : null,
    (jobs ? groupJobs(jobs) : []).map(g =>
      h(
        P.View as never,
        { key: g.id, testID: `jobs:group:${g.id}`, style: { gap: 4 } },
        h(P.Text as never, { style: styles.heading, role: 'header' }, g.label),
        g.jobs.map(j => h(JobRow, { key: j.job_id, testID: `jobs:${j.job_id}`, session, job: j, nowS })),
      ),
    ),
  );
}

/** A printer sheet's jobs: the running one with its progress, then the queued ones in order. */
export function PrinterJobs({
  client,
  session,
  printerId,
  progressPct,
  tick,
  nowS,
}: {
  client: RefabClient;
  session: RefabA2uiSession;
  printerId: PrinterId;
  progressPct?: number;
  tick: number;
  nowS: number;
}): ReturnType<typeof h> | null {
  const { primitives: P } = usePlatform();
  const { jobs, failed } = useJobs(client, { printerId, activeOnly: true }, tick);
  const base = `printer:${printerId}:jobs`;
  if (failed) return h(P.Text as never, { testID: `${base}:error`, style: styles.error }, failed);
  if (!jobs) return null;
  // The filter is the server's; keep only this printer's in case it is ignored.
  const { running, queued } = printerJobs(jobs.filter(j => j.printer_id === printerId));
  if (running.length === 0 && queued.length === 0) return h(P.Text as never, { testID: `${base}:none`, style: styles.detail }, 'No jobs.');
  return h(
    P.View as never,
    { testID: base, style: { gap: 4 } },
    running.map(j =>
      h(JobRow, {
        key: j.job_id,
        testID: `${base}:${j.job_id}`,
        session,
        job: j,
        nowS,
        showPrinter: false,
        progressPct: j.state === 'printing' || j.state === 'paused' ? progressPct : undefined,
      }),
    ),
    queued.length > 0 ? h(P.Text as never, { style: styles.strong, role: 'header' }, 'Queued') : null,
    queued.map(j => h(JobRow, { key: j.job_id, testID: `${base}:${j.job_id}`, session, job: j, nowS, showPrinter: false })),
  );
}
