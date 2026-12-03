// The menu (app-ui.md): the kill switch on top, then Printers, Jobs and
// Settings. Printers lists each printer with its chip status and Add
// printer. Jobs lists every job, grouped; a waiting job shows its approval
// card and an active or queued job its Cancel, both the human-only
// components placed by ID. Nothing here creates a job: work starts in the
// chat.

import { useEffect, useState } from 'react';
import type { HumanOnlyGate, RefabA2uiSession } from '#a2ui';
import type { RefabClient } from '../api/client.ts';
import type { JobRecord } from '../api/pending.ts';
import { groupJobs, stateText } from '../status/frame.ts';
import { agoLabel } from '../status/strip.ts';
import type { StripItem } from '../status/strip.ts';
import { Button, h, LinkRow, styles, usePlatform } from './kit.ts';
import { LocalCardView } from './local-cards.ts';
import { KillSwitchControl } from './Safety.ts';

export type MenuEntry = 'printers' | 'jobs' | 'settings';

export function MenuBody({
  gate,
  client,
  killSwitchOn,
  onOpen,
  onChanged,
}: {
  gate: HumanOnlyGate;
  client: RefabClient;
  killSwitchOn: boolean;
  onOpen: (entry: MenuEntry) => void;
  onChanged: () => void;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  return h(
    P.View as never,
    { testID: 'menu', style: { gap: 12 } },
    h(P.View as never, { style: styles.section }, h(KillSwitchControl, { gate, client, engaged: killSwitchOn, onDone: onChanged })),
    h(LinkRow, { testID: 'menu:printers', label: 'Printers', onPress: () => onOpen('printers') }),
    h(LinkRow, { testID: 'menu:jobs', label: 'Jobs', onPress: () => onOpen('jobs') }),
    h(LinkRow, { testID: 'menu:settings', label: 'Settings', onPress: () => onOpen('settings') }),
  );
}

export function PrintersBody({
  printers,
  onPrinter,
  onAdd,
}: {
  printers: readonly StripItem[];
  onPrinter: (printerId: string) => void;
  onAdd: () => void;
}): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  return h(
    P.View as never,
    { testID: 'printers', style: { gap: 12 } },
    printers.map(p => h(LinkRow, { key: p.printerId, testID: `printers:${p.printerId}`, label: p.name, detail: p.chip, onPress: () => onPrinter(p.printerId) })),
    printers.length === 0 ? h(P.Text as never, { testID: 'printers:none', style: styles.detail }, 'No printers yet.') : null,
    h(Button, { testID: 'printers:add', label: 'Add printer', tone: 'secondary', onPress: onAdd }),
  );
}

function timeOf(job: JobRecord, nowS: number): string | undefined {
  const at = job.updated_at ?? job.created_at;
  const ms = at ? Date.parse(at) : NaN;
  return Number.isFinite(ms) ? agoLabel(Math.floor(ms / 1000), nowS) : undefined;
}

function JobRow({ session, job, nowS }: { session: RefabA2uiSession; job: JobRecord; nowS: number }): ReturnType<typeof h> {
  const { primitives: P } = usePlatform();
  const waiting = job.state === 'awaiting_approval' && job.approval_request_id;
  const final = ['completed', 'failed', 'cancelled', 'not_delivered'].includes(job.state);
  const line = [job.printer_name ?? 'Removed printer', stateText(job.state), timeOf(job, nowS)].filter(Boolean).join(' · ');
  return h(
    P.View as never,
    { testID: `jobs:${job.job_id}`, style: styles.section },
    h(P.Text as never, { style: styles.strong }, job.name),
    h(P.Text as never, { testID: `jobs:${job.job_id}:line`, style: styles.detail }, line),
    waiting
      ? h(LocalCardView, { session, card: { component: 'ApprovalCard', approvalRequestId: job.approval_request_id as string } })
      : !final && job.state !== 'awaiting_approval'
        ? h(LocalCardView, { session, card: { component: 'CancelJobButton', jobId: job.job_id } })
        : null,
  );
}

/** Every job from `GET /v1/jobs`, newest first, grouped; read on open and on each frame refresh. */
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
  const [jobs, setJobs] = useState<JobRecord[] | undefined>(undefined);
  const [failed, setFailed] = useState<string | undefined>(undefined);
  useEffect(() => {
    let live = true;
    client.listJobs().then(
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
  }, [client, tick]);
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
        g.jobs.map(j => h(JobRow, { key: j.job_id, session, job: j, nowS })),
      ),
    ),
  );
}
