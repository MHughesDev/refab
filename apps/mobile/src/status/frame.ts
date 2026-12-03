// What the frame around the chat reads on each refresh (app-ui.md): the
// printers, their active jobs and the kill switch, all from the API, none of
// it from the app socket or the model. A read that fails leaves its part
// unknown (`null`); the printers' read is the one that must succeed.

import type { RefabClient } from '../api/client.ts';
import type { JobRecord, KillSwitchState } from '../api/pending.ts';
import { loadFleet } from './strip.ts';
import type { Fleet, StripItem } from './strip.ts';

export interface FrameData extends Fleet {
  /** Jobs not yet final (`GET /v1/jobs?active_only=true`), `null` when the read failed. */
  jobs: JobRecord[] | null;
  /** `null` when the read failed: Stop shows, as if not engaged. */
  killSwitch: KillSwitchState | null;
}

export async function loadFrame(client: RefabClient, nowS: number): Promise<FrameData> {
  const [fleet, jobs, killSwitch] = await Promise.all([
    loadFleet(client, nowS),
    client.listActiveJobs().catch(() => null),
    client.getKillSwitch().catch(() => null),
  ]);
  return { ...fleet, jobs, killSwitch };
}

/** A print waiting for this person's approval, with its open request. */
export interface WaitingApproval {
  jobId: string;
  approvalRequestId: string;
  jobName: string;
  printerName: string;
}

/** The approvals banner's prints, newest first as the API lists them. */
export function approvalsWaiting(jobs: readonly JobRecord[] | null): WaitingApproval[] {
  return (jobs ?? []).flatMap(j =>
    j.state === 'awaiting_approval' && j.approval_request_id
      ? [{ jobId: j.job_id, approvalRequestId: j.approval_request_id, jobName: j.name, printerName: j.printer_name ?? 'a removed printer' }]
      : [],
  );
}

/** `Waiting for your approval: <job> on <printer>`, `+N more` when several. */
export function bannerText(waiting: readonly WaitingApproval[]): string | undefined {
  if (waiting.length === 0) return undefined;
  const [first] = waiting;
  const more = waiting.length > 1 ? ` +${waiting.length - 1} more` : '';
  return `Waiting for your approval: ${first.jobName} on ${first.printerName}${more}`;
}

/** What the header's Stop does: nothing to stop, one tap for the one active printer, or the sheet. */
export type StopPlan = { kind: 'none' } | { kind: 'one'; printerId: string; name: string } | { kind: 'sheet' };

export function stopPlan(items: readonly StripItem[]): StopPlan {
  if (items.length === 0) return { kind: 'none' };
  const active = items.filter(i => i.active);
  return active.length === 1 ? { kind: 'one', printerId: active[0].printerId, name: active[0].name } : { kind: 'sheet' };
}

export type JobGroup = 'waiting' | 'active' | 'queued' | 'finished';

export const JOB_GROUPS: readonly { id: JobGroup; label: string; states: readonly string[] }[] = [
  { id: 'waiting', label: 'Waiting for approval', states: ['awaiting_approval'] },
  { id: 'active', label: 'Active', states: ['delivering', 'awaiting_bed_clear', 'starting', 'printing', 'paused'] },
  { id: 'queued', label: 'Queued', states: ['draft', 'slicing', 'ready', 'queued'] },
  { id: 'finished', label: 'Finished', states: ['completed', 'failed', 'cancelled', 'not_delivered'] },
];

/** The Jobs screen's groups, each newest first; a state the app does not know goes under Active. */
export function groupJobs(jobs: readonly JobRecord[]): { id: JobGroup; label: string; jobs: JobRecord[] }[] {
  const of = (j: JobRecord): JobGroup => JOB_GROUPS.find(g => g.states.includes(j.state))?.id ?? 'active';
  return JOB_GROUPS.map(g => ({ id: g.id, label: g.label, jobs: jobs.filter(j => of(j) === g.id) })).filter(g => g.jobs.length > 0);
}

/** `awaiting_bed_clear` → `Awaiting bed clear`. */
export function stateText(state: string): string {
  const words = state.replace(/_/g, ' ');
  return words.charAt(0).toUpperCase() + words.slice(1);
}

/** Whether a job state is final: nothing left to cancel. */
export function isFinal(state: string): boolean {
  return JOB_GROUPS.find(g => g.id === 'finished')!.states.includes(state);
}

/**
 * A printer's sheet (app-ui.md): its running job, then its queued jobs in
 * queue order (by queue position, then oldest first). The API lists jobs
 * newest first, so a job without a position keeps that order reversed.
 */
export function printerJobs(jobs: readonly JobRecord[]): { running: JobRecord[]; queued: JobRecord[] } {
  const states = (id: JobGroup): readonly string[] => JOB_GROUPS.find(g => g.id === id)!.states;
  const running = jobs.filter(j => states('active').includes(j.state));
  const queued = jobs
    .map((j, i) => ({ j, i }))
    .filter(({ j }) => states('queued').includes(j.state))
    .sort((a, b) => (a.j.queue_position ?? Infinity) - (b.j.queue_position ?? Infinity) || b.i - a.i)
    .map(({ j }) => j);
  return { running, queued };
}
