// What the frame around the chat reads on each refresh (app-ui.md): the
// printers, their active jobs and the kill switch, all from the API, none of
// it from the app socket or the model. A read that fails leaves its part
// unknown (`null`); the printers' read is the one that must succeed.
//
// Also the frame's words for what it read: job states in plain words, the
// chips' `Needs you`, the menu's counts, the empty chat's suggestions.

import type { RefabApi } from '../api/client.ts';
import type { JobRecord, KillSwitchState } from '../api/pending.ts';
import { agoLabel, leftLabel, loadFleet } from './strip.ts';
import type { Fleet, FleetReader, StatusMark, StripItem } from './strip.ts';

export interface FrameData extends Fleet {
  /** Jobs not yet final (`GET /v1/jobs?active_only=true`), `null` when the read failed. */
  jobs: JobRecord[] | null;
  /** `null` when the read failed: Stop shows, as if not engaged. */
  killSwitch: KillSwitchState | null;
}

/** What the frame reads: the fleet's reads, the active jobs and the kill switch. */
export type FrameReader = FleetReader & Pick<RefabApi, 'listActiveJobs' | 'getKillSwitch'>;

export async function loadFrame(client: FrameReader, nowS: number): Promise<FrameData> {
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

const timeOf = (j: JobRecord): number => {
  const ms = Date.parse(j.created_at ?? '');
  return Number.isFinite(ms) ? ms : NaN;
};

/**
 * The prints waiting for this person's approval, oldest first: the pinned
 * card shows the first. The API lists newest first, so without times the
 * list is reversed.
 */
export function approvalsWaiting(jobs: readonly JobRecord[] | null): WaitingApproval[] {
  const waiting = (jobs ?? [])
    .map((j, i) => ({ j, i }))
    .filter(({ j }) => j.state === 'awaiting_approval' && !!j.approval_request_id)
    .sort((a, b) => {
      const [ta, tb] = [timeOf(a.j), timeOf(b.j)];
      return Number.isFinite(ta) && Number.isFinite(tb) && ta !== tb ? ta - tb : b.i - a.i;
    });
  return waiting.map(({ j }) => ({
    jobId: j.job_id,
    approvalRequestId: j.approval_request_id as string,
    jobName: j.name,
    printerName: j.printer_name ?? 'a removed printer',
  }));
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
  { id: 'queued', label: 'Up next', states: ['draft', 'slicing', 'ready', 'queued'] },
  { id: 'finished', label: 'Finished', states: ['completed', 'failed', 'cancelled', 'not_delivered'] },
];

const statesOf = (id: JobGroup): readonly string[] => JOB_GROUPS.find(g => g.id === id)!.states;

/** The Jobs screen's groups, each newest first; a state the app does not know goes under Active. */
export function groupJobs(jobs: readonly JobRecord[]): { id: JobGroup; label: string; jobs: JobRecord[] }[] {
  const of = (j: JobRecord): JobGroup => JOB_GROUPS.find(g => g.states.includes(j.state))?.id ?? 'active';
  return JOB_GROUPS.map(g => ({ id: g.id, label: g.label, jobs: jobs.filter(j => of(j) === g.id) })).filter(g => g.jobs.length > 0);
}

const JOB_WORDS: Record<string, string> = {
  awaiting_approval: 'Needs your OK',
  delivering: 'Sending to printer',
  awaiting_bed_clear: 'Check the bed',
  starting: 'Starting',
  printing: 'Printing',
  paused: 'Paused',
  draft: 'Getting ready',
  slicing: 'Slicing',
  ready: 'Ready to print',
  queued: 'Up next',
  completed: 'Done',
  failed: 'Failed',
  cancelled: 'Cancelled',
  not_delivered: 'Not sent',
};

/** A job state in plain words (app-ui.md: never a state name): `awaiting_approval` → `Needs your OK`. */
export function stateText(state: string): string {
  return JOB_WORDS[state] ?? 'In progress';
}

/**
 * What routing did to a job, in words (desktop-app.md, Jobs; ADR-0046):
 * `Moved from <printer>` after a re-route, `Picked for you` when the router
 * chose its printer, and `Waiting for a printer` while no other printer can
 * take it. `undefined` for a job that named its printer.
 */
export function routingNote(job: Pick<JobRecord, 'routing' | 'routed' | 'waiting_for' | 'routed_from_name'>): string | undefined {
  if (job.waiting_for === 'printer') return 'Waiting for a printer';
  if (job.routed?.from_printer_id) return `Moved from ${job.routed_from_name ?? 'a removed printer'}`;
  if (job.routing === 'best') return 'Picked for you';
  return undefined;
}

/** Whether a job state is final: nothing left to cancel. */
export function isFinal(state: string): boolean {
  return statesOf('finished').includes(state);
}

/**
 * A printer's page (app-ui.md): its running job, then its queued jobs in
 * queue order (by queue position, then oldest first). The API lists jobs
 * newest first, so a job without a position keeps that order reversed.
 */
export function printerJobs(jobs: readonly JobRecord[]): { running: JobRecord[]; queued: JobRecord[] } {
  const running = jobs.filter(j => statesOf('active').includes(j.state));
  const queued = jobs
    .map((j, i) => ({ j, i }))
    .filter(({ j }) => statesOf('queued').includes(j.state))
    .sort((a, b) => (a.j.queue_position ?? Infinity) - (b.j.queue_position ?? Infinity) || b.i - a.i)
    .map(({ j }) => j);
  return { running, queued };
}

/** A printer's last finished jobs, newest first (the page's Recent prints). */
export function recentPrints(jobs: readonly JobRecord[], count = 5): JobRecord[] {
  return jobs.filter(j => isFinal(j.state)).slice(0, count);
}

/** Printers with a job waiting for this person: an approval, or the bed-clear check at start. */
export function printersNeedingYou(jobs: readonly JobRecord[] | null): Set<string> {
  return new Set(
    (jobs ?? [])
      .filter(j => (j.state === 'awaiting_approval' && !!j.approval_request_id) || j.state === 'awaiting_bed_clear')
      .flatMap(j => (j.printer_id ? [j.printer_id] : [])),
  );
}

/** A chip's mark and one word, with `Needs you` for a job waiting on this printer. */
export function chipOf(item: StripItem, needsYou: ReadonlySet<string>): { word: string; mark: StatusMark } {
  if (needsYou.has(item.printerId) && item.mark !== 'offline') return { word: 'Needs you', mark: 'needs_you' };
  return { word: item.word, mark: item.mark };
}

/**
 * The Printers row's line: the status word and at most one fact
 * (`Printing · 42% · 38 min left`, `Ready`, `Needs your OK`, `Offline · 2 h ago`).
 */
export function printerLine(item: StripItem, needsYou: ReadonlySet<string>, nowS: number): string {
  if (needsYou.has(item.printerId) && item.mark !== 'offline') return 'Needs your OK';
  if (item.mark === 'offline') return item.lastSeenAt !== null ? `Offline · ${agoLabel(item.lastSeenAt, nowS)}` : 'Offline';
  if (item.mark === 'printing') {
    const pct = item.progressPct !== undefined ? `${Math.round(item.progressPct)}%` : undefined;
    return ['Printing', pct, leftLabel(item.etaS)].filter(Boolean).join(' · ');
  }
  return item.stateLabel;
}

/** The menu's line under Printers: `2 connected`, `1 connected · 1 offline`, `None yet`. */
export function printersCount(items: readonly StripItem[]): string {
  if (items.length === 0) return 'None yet';
  const offline = items.filter(i => i.mark === 'offline').length;
  const connected = items.length - offline;
  return [connected > 0 ? `${connected} connected` : undefined, offline > 0 ? `${offline} offline` : undefined].filter(Boolean).join(' · ');
}

/** The menu's line under Jobs (`1 printing · 2 waiting`) and its badge: what needs this person. */
export function jobsCount(jobs: readonly JobRecord[] | null): { line: string; badge: number } {
  const list = jobs ?? [];
  const count = (states: readonly string[]): number => list.filter(j => states.includes(j.state)).length;
  const printing = count(['printing', 'starting', 'delivering']);
  const paused = count(['paused']);
  const waiting = count(['awaiting_approval', 'awaiting_bed_clear']);
  const next = count(statesOf('queued'));
  const parts = [
    printing > 0 ? `${printing} printing` : undefined,
    paused > 0 ? `${paused} paused` : undefined,
    waiting > 0 ? `${waiting} waiting` : undefined,
    next > 0 ? `${next} up next` : undefined,
  ].filter(Boolean);
  return { line: jobs === null ? 'All your prints' : parts.length > 0 ? parts.join(' · ') : 'Nothing running', badge: waiting };
}

export type SuggestionIcon = 'plus' | 'chat' | 'file' | 'camera' | 'printer' | 'pencil';

export interface Suggestion {
  id: string;
  text: string;
  icon: SuggestionIcon;
}

/**
 * The empty chat's three suggestions (app-ui.md, "Home: the chat"), which
 * follow what exists: with no printer `Add my printer` first; with a job
 * printing `How is my print going?` first; otherwise `Print a file`, then
 * `Make a part from photos` once Photos → CAD is served (until then
 * `Check my printer`), and `Design something new`.
 */
export function suggestions(items: readonly StripItem[], jobs: readonly JobRecord[] | null, photosToCad = false): Suggestion[] {
  const all: Suggestion[] = [];
  const printing = items.some(i => i.mark === 'printing') || (jobs ?? []).some(j => j.state === 'printing');
  if (items.length === 0) all.push({ id: 'add-printer', text: 'Add my printer', icon: 'plus' });
  else if (printing) all.push({ id: 'progress', text: 'How is my print going?', icon: 'chat' });
  all.push({ id: 'print-file', text: 'Print a file', icon: 'file' });
  if (photosToCad) all.push({ id: 'photos', text: 'Make a part from photos', icon: 'camera' });
  else if (items.length > 0 && !printing) all.push({ id: 'check-printer', text: 'Check my printer', icon: 'printer' });
  all.push({ id: 'design', text: 'Design something new', icon: 'pencil' });
  return all.slice(0, 3);
}
