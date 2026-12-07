// The typed client for the Refab server's API, shared by the phone and the
// Windows window (ADR-0035). Every request goes through the injected
// transport (./transport.ts), which adds the server's address and the
// credential: this client never holds either, so it cannot log or leak them.
//
// Human-only actions are called only from a person's own tap or click; the
// server and the bridge decide every safety rule (safety-policy.md), not
// this client.

import type { JobId, PrinterId } from '@refab/protocol';
import type {
  AccessCodeRequest,
  ApprovalRequestRecord,
  ApprovalRequestResponse,
  ApproveRequest,
  BedClearRequest,
  CancelRequest,
  DenyRequest,
  JobRecord,
  JobResponse,
  KillSwitchRequest,
  KillSwitchResponse,
  KillSwitchState,
  MePendingFields,
} from './pending.ts';
import type { ComputeResponse, ComputeStatus, PinnedTier } from './compute.ts';
import { remoteLinkOf } from './remote-link.ts';
import type { RemoteLinkChange, RemoteLinkStatus } from './remote-link.ts';
import type {
  ConfirmRequest,
  ConfirmResponse,
  InstallSettingsDoc,
  LogAddRequest,
  LogEditRequest,
  LogEntry,
  LogEntryResponse,
  LogFilter,
  LogPage,
  Proposal,
  ProposalResponse,
  ProposalsResponse,
  SettingsMark,
  UndoRequest,
  YesNo,
} from './logbook.ts';
import type {
  DeletedResponse,
  NoteRequest,
  NoteResponse,
  Project,
  ProjectFile,
  ProjectFileRole,
  ProjectFilesResponse,
  ProjectListStatus,
  ProjectNote,
  ProjectResponse,
  ProjectsResponse,
  ProjectChangeRequest,
  ProjectSummary,
} from './projects.ts';
import type { AssistantCheck, AssistantDocument, AssistantModelsResponse, AssistantSettingsChange, ModelKeyName } from '../assistant/settings.ts';
import { TransportError } from './transport.ts';
import type { ApiTransport, HttpMethod } from './transport.ts';
import type {
  AccessCodeResponse,
  AddPrinterRequest,
  AddPrinterResponse,
  ConnectionRequest,
  ProbeRequest,
  ProbeResponse,
  ApiErrorBody,
  ChangeRequest,
  ChangeResponse,
  ControlSentResponse,
  DeviceRecord,
  DevicesResponse,
  FileRecord,
  FileResponse,
  HomeRequest,
  MoveRequest,
  MeResponse,
  PrinterQueryAnswer,
  PrinterQueryRequest,
  PrinterRecord,
  PrinterResponse,
  PrintersResponse,
  PrinterProfile,
  PrinterProfileResponse,
  PrinterSettingsDoc,
  RenamePrinterRequest,
  ScanResponse,
  SlicerResponse,
  SlicerStatus,
  SecretBody,
  SecretName,
  StopResponse,
  TemperatureRequest,
} from './types.ts';

/** The server answered with an error. */
export class RefabApiError extends Error {
  readonly status: number;
  readonly code: string;
  /** The error's other fields (`key`, `detail`, `origin`, …); never a secret. */
  readonly details: Readonly<Record<string, unknown>>;

  constructor(status: number, code: string, message: string, details: Record<string, unknown> = {}) {
    super(message);
    this.name = 'RefabApiError';
    this.status = status;
    this.code = code;
    this.details = details;
  }

  /** The credential is no longer accepted (the phone was removed in the tray). */
  get unpaired(): boolean {
    return this.status === 401;
  }
}

export const PC_UNREACHABLE_MESSAGE =
  "Can't reach your PC. Your phone must be on the same network (the same Wi-Fi) as the PC running Refab, and the PC must be on with the Refab tray running.";

/** remote-link.md, "The phone": the away-from-home link found no path within 15 s. */
export const LINK_UNREACHABLE_MESSAGE =
  "Can't reach your PC from this network. Try Wi-Fi, or check that Reach from anywhere is on in Refab on your PC.";

export const CERTIFICATE_MISMATCH_MESSAGE =
  "The PC answered with a different certificate from the one this phone paired with, so Refab refused to talk to it. If you reinstalled Refab on the PC, pair this phone again from the tray.";

/**
 * The PC did not answer: on the phone, nearly always, the phone is not on the
 * PC's network; with kind `no_path`, its away-from-home link failed too.
 */
export class PcUnreachableError extends Error {
  readonly kind: TransportError['kind'];

  constructor(kind: TransportError['kind']) {
    super(kind === 'no_path' ? LINK_UNREACHABLE_MESSAGE : PC_UNREACHABLE_MESSAGE);
    this.name = 'PcUnreachableError';
    this.kind = kind;
  }
}

/** The server's certificate is not the one pinned at pairing: nothing was sent past the handshake. */
export class CertificateMismatchError extends Error {
  constructor() {
    super(CERTIFICATE_MISMATCH_MESSAGE);
    this.name = 'CertificateMismatchError';
  }
}

/** Maps a transport's failure to the error the screens show. */
export function errorFromTransport(e: unknown): Error {
  if (e instanceof TransportError) {
    return e.kind === 'certificate_mismatch' ? new CertificateMismatchError() : new PcUnreachableError(e.kind);
  }
  return new PcUnreachableError('failed');
}

/** The server's error body (`{"error": {"code", "message"}}`) as a RefabApiError. */
export function parseError(status: number, body: string): RefabApiError {
  try {
    const parsed = JSON.parse(body) as Partial<ApiErrorBody>;
    if (parsed.error && typeof parsed.error.code === 'string') {
      const { code, message, ...details } = parsed.error as { code: string; message?: unknown } & Record<string, unknown>;
      return new RefabApiError(status, code, String(message ?? code), details);
    }
  } catch {
    // Not JSON: fall through.
  }
  return new RefabApiError(status, `http_${status}`, `The PC answered ${status}.`);
}

/** Path segments are IDs from the API; encode them anyway. */
function seg(id: string): string {
  return encodeURIComponent(id);
}

/** One JSON request through the transport: the answer's body, or a RefabApiError, PcUnreachableError or CertificateMismatchError. */
export async function requestJson<T>(transport: ApiTransport, method: HttpMethod, path: string, body?: unknown): Promise<T> {
  const headers: Record<string, string> = { Accept: 'application/json' };
  let encoded: string | undefined;
  if (body !== undefined) {
    headers['Content-Type'] = 'application/json';
    encoded = JSON.stringify(body);
  }
  let res;
  try {
    res = await transport.request({ method, path, headers, body: encoded });
  } catch (e) {
    throw errorFromTransport(e);
  }
  if (res.status < 200 || res.status >= 300) throw parseError(res.status, res.body);
  if (res.status === 204 || res.body.length === 0) return undefined as T;
  return JSON.parse(res.body) as T;
}

/** An agent grant as `GET /v1/grants` lists it (the fields the apps read). */
export interface GrantSummary {
  agent_id: string;
  name: string;
  kind: string;
  revoked: boolean;
  suspended: boolean;
}

/** An activity entry as `GET /v1/activity` lists it (the fields the apps read). */
export interface SystemActivity {
  activity_id: string;
  at: number;
  action: string;
  printer_id: string | null;
  detail: unknown;
}

export class RefabApi {
  private readonly transport: ApiTransport;

  constructor(transport: ApiTransport) {
    this.transport = transport;
  }

  protected call<T>(method: HttpMethod, path: string, body?: unknown): Promise<T> {
    return requestJson<T>(this.transport, method, path, body);
  }

  /** Keeps the transport (which may hold a credential) out of `JSON.stringify`. */
  toJSON(): unknown {
    return {};
  }

  // --- Reads -------------------------------------------------------------------

  me(): Promise<MeResponse & MePendingFields> {
    return this.call('GET', '/v1/me');
  }

  async listPrinters(): Promise<PrinterRecord[]> {
    return (await this.call<PrintersResponse>('GET', '/v1/printers')).printers;
  }

  async getPrinter(printerId: PrinterId): Promise<PrinterRecord> {
    return (await this.call<PrinterResponse>('GET', `/v1/printers/${seg(printerId)}`)).printer;
  }

  /** `GET /v1/grants`: every agent grant, for naming them (managed only in the tray). */
  async listGrants(): Promise<GrantSummary[]> {
    return (await this.call<{ grants: GrantSummary[] }>('GET', '/v1/grants')).grants;
  }

  /** `GET /v1/activity?printer_id=…&actor=system`: what the system did on a printer, newest first (a person only). */
  async listSystemActivity(printerId: PrinterId, limit = 20): Promise<SystemActivity[]> {
    const q = `printer_id=${encodeURIComponent(printerId)}&actor=system&limit=${limit}`;
    return (await this.call<{ activity: SystemActivity[] }>('GET', `/v1/activity?${q}`)).activity;
  }

  async listDevices(): Promise<DeviceRecord[]> {
    return (await this.call<DevicesResponse>('GET', '/v1/devices')).devices;
  }

  /** `GET /v1/printers/{printer_id}/profile`: the effective profile, each value with its source (printers-api.md, "Printer profile"). */
  async getPrinterProfile(printerId: PrinterId): Promise<PrinterProfile> {
    return (await this.call<PrinterProfileResponse>('GET', `/v1/printers/${seg(printerId)}/profile`)).profile;
  }

  getPrinterSettings(printerId: PrinterId): Promise<PrinterSettingsDoc> {
    return this.call('GET', `/v1/settings/printer/${seg(printerId)}`);
  }

  /** PENDING route (M1-10). */
  async getApprovalRequest(approvalRequestId: string): Promise<ApprovalRequestRecord> {
    return (await this.call<ApprovalRequestResponse>('GET', `/v1/approvals/${seg(approvalRequestId)}`)).approval_request;
  }

  /** PENDING route (M1-10). */
  async getJob(jobId: JobId): Promise<JobRecord> {
    return (await this.call<JobResponse>('GET', `/v1/jobs/${seg(jobId)}`)).job;
  }

  /** `GET /v1/jobs?active_only=true`: jobs not yet completed, failed, cancelled or not delivered. */
  async listActiveJobs(): Promise<JobRecord[]> {
    return (await this.call<{ jobs: JobRecord[] }>('GET', '/v1/jobs?active_only=true')).jobs;
  }

  /**
   * `GET /v1/jobs?printer_id=&active_only=&limit=`: jobs newest first
   * (jobs-api.md; `limit` 1–200, the server's default 50). The Jobs screen
   * reads every job; a printer's page reads its own jobs not yet final.
   */
  async listJobs(filter: { printerId?: PrinterId; activeOnly?: boolean; limit?: number } = {}): Promise<JobRecord[]> {
    const query = [
      filter.printerId ? `printer_id=${encodeURIComponent(filter.printerId)}` : undefined,
      filter.activeOnly ? 'active_only=true' : undefined,
      `limit=${filter.limit ?? 100}`,
    ].filter(Boolean);
    return (await this.call<{ jobs: JobRecord[] }>('GET', `/v1/jobs?${query.join('&')}`)).jobs;
  }

  /** `GET /v1/kill-switch`: whether it is engaged. */
  async getKillSwitch(): Promise<KillSwitchState> {
    return (await this.call<KillSwitchResponse>('GET', '/v1/kill-switch')).kill_switch;
  }

  // --- Saved projects (projects.md "HTTP API"; ADR-0033) ------------------------

  /**
   * `GET /v1/projects?status=&limit=`: most recently updated first.
   * `status` `active` (the server's default), `archived` or `all`; `limit`
   * 1–200, here 200 so a person sees every project they kept.
   */
  async listProjects(filter: { status?: ProjectListStatus; limit?: number } = {}): Promise<ProjectSummary[]> {
    const query = [filter.status ? `status=${encodeURIComponent(filter.status)}` : undefined, `limit=${filter.limit ?? 200}`].filter(Boolean);
    return (await this.call<ProjectsResponse>('GET', `/v1/projects?${query.join('&')}`)).projects;
  }

  /** `GET /v1/projects/{project_id}`: the project with its designs, files, print jobs and notes. */
  async getProject(projectId: string): Promise<Project> {
    return (await this.call<ProjectResponse>('GET', `/v1/projects/${seg(projectId)}`)).project;
  }

  /** `GET /v1/projects/{project_id}/files?role=`: its files, optionally of one role. */
  async listProjectFiles(projectId: string, role?: ProjectFileRole): Promise<ProjectFile[]> {
    const query = role ? `?role=${encodeURIComponent(role)}` : '';
    return (await this.call<ProjectFilesResponse>('GET', `/v1/projects/${seg(projectId)}/files${query}`)).files;
  }

  /**
   * A person's note on an active project (`POST /v1/projects/{project_id}/notes`,
   * a person's route): called only from the person's own tap. The server
   * logs that a note was added, never its text.
   */
  async addProjectNote(projectId: string, text: string): Promise<ProjectNote> {
    const body: NoteRequest = { text };
    return (await this.call<NoteResponse>('POST', `/v1/projects/${seg(projectId)}/notes`, body)).note;
  }

  // The person's own project changes (projects.md "HTTP API": person routes;
  // an agent credential gets `403 human_only`). Called only from a person's
  // tap on ProjectCard or ProjectImportCard, never with a value an agent gave.

  /** `PATCH /v1/projects/{project_id}` with `{name}` (1–64 characters, trimmed by the server). */
  async renameProject(projectId: string, name: string): Promise<Project> {
    const body: ProjectChangeRequest = { name };
    return (await this.call<ProjectResponse>('PATCH', `/v1/projects/${seg(projectId)}`, body)).project;
  }

  /** `PATCH /v1/projects/{project_id}` with `{status}`: archive, or bring an archived project back. */
  async setProjectArchived(projectId: string, archived: boolean): Promise<Project> {
    const body: ProjectChangeRequest = { status: archived ? 'archived' : 'active' };
    return (await this.call<ProjectResponse>('PATCH', `/v1/projects/${seg(projectId)}`, body)).project;
  }

  /** `DELETE /v1/projects/{project_id}`: its folder, designs, files and notes; `409 project_in_use` while it works. */
  async deleteProject(projectId: string): Promise<void> {
    await this.call<DeletedResponse>('DELETE', `/v1/projects/${seg(projectId)}`);
  }

  /** `PATCH /v1/projects/{project_id}/notes/{note_id}` with the person's text. */
  async editProjectNote(projectId: string, noteId: string, text: string): Promise<ProjectNote> {
    const body: NoteRequest = { text };
    return (await this.call<NoteResponse>('PATCH', `/v1/projects/${seg(projectId)}/notes/${seg(noteId)}`, body)).note;
  }

  /** `DELETE /v1/projects/{project_id}/notes/{note_id}`. */
  async deleteProjectNote(projectId: string, noteId: string): Promise<void> {
    await this.call<DeletedResponse>('DELETE', `/v1/projects/${seg(projectId)}/notes/${seg(noteId)}`);
  }

  /** `POST /v1/projects/import` with `{file_id}`: a `.refab` the person uploaded; `422 bad_project` names the first problem. */
  async importProject(fileId: string): Promise<Project> {
    // Backticks: tools/check_boundaries.py reads `import` before a quote as an import.
    return (await this.call<ProjectResponse>('POST', `/v1/projects/import`, { file_id: fileId })).project;
  }

  /** `GET /v1/files/{file_id}`: an uploaded file's name and size. */
  async getFile(fileId: string): Promise<FileRecord> {
    return (await this.call<FileResponse>('GET', `/v1/files/${seg(fileId)}`)).file;
  }

  // --- Compute tiers (photos-to-cad.md "Compute tiers"; jobs-api.md "Designs") ----

  /** `GET /v1/compute`: the detected tier, the pin, the GPU and the engine pack. */
  async getCompute(): Promise<ComputeStatus> {
    return (await this.call<ComputeResponse>('GET', '/v1/compute')).compute;
  }

  /** `PUT /v1/compute/pin`: a person's ceiling, `null` for none (a person's route). */
  async setComputePin(tier: PinnedTier): Promise<ComputeStatus> {
    return (await this.call<ComputeResponse>('PUT', '/v1/compute/pin', { tier })).compute;
  }

  /** `POST /v1/compute/detect`: look at the PC's graphics again (a person's route); a detection running is joined. */
  async detectCompute(): Promise<ComputeStatus> {
    return (await this.call<ComputeResponse>('POST', '/v1/compute/detect', {})).compute;
  }

  // --- The remote link (remote-link.md "The Windows app"; ADR-0055) -------------
  // Tray only on the server. Only the Windows app's own Reach from anywhere
  // switch changes it, from a person's click; the phone never calls these.

  /** `GET /v1/remote-link`: on or off, the port, the public addresses, the NAT and the phones connected now. */
  async getRemoteLink(): Promise<RemoteLinkStatus> {
    return remoteLinkOf(await this.call<unknown>('GET', '/v1/remote-link'));
  }

  /** `POST /v1/remote-link {enabled}`: the link on or off (tray only, human only). */
  async setRemoteLink(enabled: boolean): Promise<RemoteLinkStatus> {
    const change: RemoteLinkChange = { enabled };
    return remoteLinkOf(await this.call<unknown>('POST', '/v1/remote-link', change));
  }

  // --- The person's manual controls (jobs-api.md "Pause", "Printer controls") ----
  // Not human-only actions (an agent with `control` has its own tools), but
  // these routes take a person: called only from the person's own buttons.

  /** `job.pause`, sent once; the job shows `paused` when the printer reports it. */
  pauseJob(jobId: JobId): Promise<unknown> {
    return this.call('POST', `/v1/jobs/${seg(jobId)}/pause`);
  }

  /** `job.resume`; after a fault pause the server adds the person's token. */
  resumeJob(jobId: JobId): Promise<unknown> {
    return this.call('POST', `/v1/jobs/${seg(jobId)}/resume`);
  }

  /** A heater target in °C (0 = off). The server and the bridge decide the caps. */
  setTemperature(printerId: PrinterId, body: TemperatureRequest): Promise<ControlSentResponse> {
    return this.call('POST', `/v1/printers/${seg(printerId)}/temperature`, body);
  }

  /** Home the axes. */
  homePrinter(printerId: PrinterId, body: HomeRequest): Promise<ControlSentResponse> {
    return this.call('POST', `/v1/printers/${seg(printerId)}/home`, body);
  }

  /** Jog the axes by a relative distance in mm. */
  movePrinter(printerId: PrinterId, body: MoveRequest): Promise<ControlSentResponse> {
    return this.call('POST', `/v1/printers/${seg(printerId)}/move`, body);
  }

  /** Ask the printer one named read-only question; waits up to 15 s for its answer. */
  queryPrinter(printerId: PrinterId, body: PrinterQueryRequest): Promise<PrinterQueryAnswer> {
    return this.call('POST', `/v1/printers/${seg(printerId)}/query`, body);
  }

  // --- Human-only actions: called only from a person's tap ----------------------

  /** Human-only. PENDING body (the route answers 501 until M1-10). */
  approveJob(jobId: JobId, body: ApproveRequest): Promise<unknown> {
    return this.call('POST', `/v1/jobs/${seg(jobId)}/approve`, body);
  }

  /** Human-only. PENDING body (the route answers 501 until M1-10). */
  denyJob(jobId: JobId, body: DenyRequest): Promise<unknown> {
    return this.call('POST', `/v1/jobs/${seg(jobId)}/deny`, body);
  }

  /** Human-only. PENDING body (the route answers 501 until M1-10). */
  confirmBedClear(jobId: JobId): Promise<unknown> {
    const body: BedClearRequest = { confirmed: true };
    return this.call('POST', `/v1/jobs/${seg(jobId)}/bed-clear`, body);
  }

  /** Human-only. PENDING body (the route answers 501 until M1-10). */
  cancelJob(jobId: JobId): Promise<unknown> {
    const body: CancelRequest = {};
    return this.call('POST', `/v1/jobs/${seg(jobId)}/cancel`, body);
  }

  /** Human-only: ask every connected bridge which printers it sees (up to about 3 s). */
  scanPrinters(): Promise<ScanResponse> {
    return this.call('POST', '/v1/printers/scan', {});
  }

  /** Human-only: add a printer to a bridge. A network printer needs a recent scan or probe (M2). */
  addPrinter(request: AddPrinterRequest): Promise<AddPrinterResponse> {
    return this.call('POST', '/v1/printers', request);
  }

  /** Human-only (M2): the bridge identifies the printer at an address the person typed (up to about 8 s). */
  probePrinter(request: ProbeRequest): Promise<ProbeResponse> {
    return this.call('POST', '/v1/printers/probe', request);
  }

  /** Human-only (M2): the person's "Use new address" for a network printer. */
  changePrinterConnection(printerId: PrinterId, request: ConnectionRequest): Promise<PrinterResponse> {
    return this.call('POST', `/v1/printers/${seg(printerId)}/connection`, request);
  }

  /** Human-only (M2): "It's the same printer", lifting the identity check. */
  confirmPrinterIdentity(printerId: PrinterId): Promise<PrinterResponse> {
    return this.call('POST', `/v1/printers/${seg(printerId)}/identity/confirm`, {});
  }

  /** Human-only: `printer.emergency_stop`. */
  stopPrinter(printerId: PrinterId): Promise<StopResponse> {
    return this.call('POST', `/v1/printers/${seg(printerId)}/stop`);
  }

  /** Human-only. PENDING body (the route answers 501 until M1-10). */
  engageKillSwitch(): Promise<unknown> {
    const body: KillSwitchRequest = {};
    return this.call('POST', '/v1/kill-switch', body);
  }

  /**
   * Human-only: release the kill switch (held jobs back into the queue, the
   * suspended grants get their scopes back; auto-approve stays off). Called
   * only from a person's tap, with a user activation from its own press.
   */
  releaseKillSwitch(): Promise<unknown> {
    const body: KillSwitchRequest = {};
    return this.call('POST', '/v1/kill-switch/release', body);
  }

  /** Human-only: a settings change on a printer's layer. */
  changePrinterSettings(printerId: PrinterId, change: ChangeRequest): Promise<ChangeResponse> {
    return this.call('PATCH', `/v1/settings/printer/${seg(printerId)}`, change);
  }

  /**
   * Human-only: the person's Rename (`PATCH /v1/printers/{printer_id}`,
   * printers-api.md "Renaming a printer"), from the person's own tap. The
   * server trims the name and answers the printer with it.
   */
  async renamePrinter(printerId: PrinterId, name: string): Promise<PrinterRecord> {
    const body: RenamePrinterRequest = { name };
    return (await this.call<PrinterResponse>('PATCH', `/v1/printers/${seg(printerId)}`, body)).printer;
  }

  // --- The slicer on the PC (jobs-api.md "Slicer"; G-01) ------------------------

  /** `GET /v1/slicer`: the slicer the PC uses (a person's read). */
  async getSlicer(): Promise<SlicerStatus> {
    return (await this.call<SlicerResponse>('GET', '/v1/slicer')).slicer;
  }

  /** `POST /v1/slicer/find` (`Find again`, tray only): forget a chosen program and look again. */
  async findSlicer(): Promise<SlicerStatus> {
    return (await this.call<SlicerResponse>('POST', '/v1/slicer/find', {})).slicer;
  }

  // --- The logbook, Undo, confirming and proposals (ADR-0037) ------------------
  // Reads take `view`; every write is a person's route, called only from
  // the person's own tap. None of them ever reaches the Assistant.

  /**
   * `GET /v1/printers/{printer_id}/log`: entries newest first, the counters,
   * the reminders due and the next page's `before`.
   */
  getPrinterLog(printerId: PrinterId, filter: LogFilter = {}): Promise<LogPage> {
    const query = [
      ...(filter.kinds ?? []).map(k => `kind=${encodeURIComponent(k)}`),
      ...(filter.sources ?? []).map(s => `source=${encodeURIComponent(s)}`),
      filter.openQuestions !== undefined ? `open_questions=${filter.openQuestions}` : undefined,
      filter.before ? `before=${encodeURIComponent(filter.before)}` : undefined,
      filter.limit !== undefined ? `limit=${filter.limit}` : undefined,
    ].filter(Boolean);
    return this.call('GET', `/v1/printers/${seg(printerId)}/log${query.length > 0 ? `?${query.join('&')}` : ''}`);
  }

  /** Human-only: the person's `Log a change`, one `person` entry. */
  async addLogEntry(printerId: PrinterId, request: LogAddRequest): Promise<LogEntry> {
    return (await this.call<LogEntryResponse>('POST', `/v1/printers/${seg(printerId)}/log`, request)).entry;
  }

  /** Human-only: the person edits an entry's kind, text or time. */
  async editLogEntry(printerId: PrinterId, entryId: string, edit: LogEditRequest): Promise<LogEntry> {
    return (await this.call<LogEntryResponse>('PATCH', `/v1/printers/${seg(printerId)}/log/${seg(entryId)}`, edit)).entry;
  }

  /** Human-only: the person deletes an entry. Its settings changes stay (Undo is separate). */
  async deleteLogEntry(printerId: PrinterId, entryId: string): Promise<void> {
    await this.call('DELETE', `/v1/printers/${seg(printerId)}/log/${seg(entryId)}`);
  }

  /** Human-only: the person's `Yes` or `No` to an entry's `Did you…?` question. */
  async answerLogEntry(printerId: PrinterId, entryId: string, answer: YesNo): Promise<LogEntry> {
    return (await this.call<LogEntryResponse>('POST', `/v1/printers/${seg(printerId)}/log/${seg(entryId)}/answer`, { answer })).entry;
  }

  /** Human-only: Undo one settings version of a printer's layer (a change by the person). */
  undoPrinterVersion(printerId: PrinterId, version: number, request: UndoRequest = {}): Promise<ChangeResponse> {
    return this.call('POST', `/v1/settings/printer/${seg(printerId)}/versions/${seg(String(version))}/undo`, request);
  }

  /** Human-only: the person confirms agent-set values as right, at the layer's `version`. */
  async confirmPrinterValues(printerId: PrinterId, request: ConfirmRequest): Promise<Record<string, SettingsMark>> {
    return (await this.call<ConfirmResponse>('POST', `/v1/settings/printer/${seg(printerId)}/confirm`, request)).marks;
  }

  /** `GET /v1/settings/proposals?printer_id=`: the waiting proposals, newest first. */
  async listProposals(filter: { printerId?: PrinterId } = {}): Promise<Proposal[]> {
    const query = filter.printerId ? `?printer_id=${encodeURIComponent(filter.printerId)}` : '';
    return (await this.call<ProposalsResponse>('GET', `/v1/settings/proposals${query}`)).proposals;
  }

  /** `GET /v1/settings/proposals/{proposal_id}`: one proposal, whatever its state. */
  async getProposal(proposalId: string): Promise<Proposal> {
    return (await this.call<ProposalResponse>('GET', `/v1/settings/proposals/${seg(proposalId)}`)).proposal;
  }

  /** Human-only: `Not now` on a proposal. */
  async dismissProposal(proposalId: string): Promise<Proposal> {
    return (await this.call<ProposalResponse>('POST', `/v1/settings/proposals/${seg(proposalId)}/dismiss`, {})).proposal;
  }

  /** `GET /v1/settings/install`: the install's settings document. */
  getInstallSettings(): Promise<InstallSettingsDoc> {
    return this.call('GET', '/v1/settings/install');
  }

  /** Human-only: a settings change on the install's layer. */
  changeInstallSettings(change: ChangeRequest): Promise<unknown> {
    return this.call('PATCH', '/v1/settings/install', change);
  }

  /** Human-only: a secret, written and never read back. */
  async putSecret(name: SecretName, value: string): Promise<void> {
    const body: SecretBody = { value };
    await this.call('PUT', `/v1/secrets/${seg(name)}`, body);
  }

  // --- Settings → Assistant (ADR-0038; app-socket.md "Usage meter", "Settings",
  // "Check connection", "The model API keys"). A person's routes (an agent
  // gets `403 human_only`), called only from the person's own press.

  /** `GET /v1/assistant`: the settings, whether each key is set (never a key), usage, status and the last check. */
  getAssistant(): Promise<AssistantDocument> {
    return this.call('GET', '/v1/assistant');
  }

  /** Human-only: `PATCH /v1/assistant/settings`, one change by the person; answers the document as it is now. */
  changeAssistantSettings(change: AssistantSettingsChange): Promise<AssistantDocument> {
    return this.call('PATCH', '/v1/assistant/settings', change);
  }

  /** Human-only: `POST /v1/assistant/check`, Check connection on the saved settings. */
  checkAssistantConnection(): Promise<AssistantCheck> {
    return this.call('POST', '/v1/assistant/check');
  }

  /** `GET /v1/assistant/models`: what the saved OpenAI-compatible address lists, as suggestions. */
  async listAssistantModels(): Promise<string[]> {
    return (await this.call<AssistantModelsResponse>('GET', '/v1/assistant/models')).models;
  }

  /**
   * Human-only: a model key, written and never read back. The
   * OpenAI-compatible key goes with `origin`, the saved address's, which the
   * server checks; the Anthropic key takes none.
   */
  async putModelKey(name: ModelKeyName, value: string, origin?: string): Promise<void> {
    const body: SecretBody = name === 'openai-compatible-api-key' ? { value, origin } : { value };
    await this.call('PUT', `/v1/secrets/${seg(name)}`, body);
  }

  /** Human-only: `DELETE /v1/secrets/{name}`. */
  async removeModelKey(name: ModelKeyName): Promise<void> {
    await this.call('DELETE', `/v1/secrets/${seg(name)}`);
  }

  /**
   * Human-only (M2): replace a network printer's API key. The key is relayed once to the bridge
   * and never stored or answered; the answer is the bridge's check.
   */
  putAccessCode(printerId: PrinterId, value: string): Promise<AccessCodeResponse> {
    const body: AccessCodeRequest = { value };
    return this.call('PUT', `/v1/printers/${seg(printerId)}/access-code`, body);
  }
}
