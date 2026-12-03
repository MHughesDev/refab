// The typed client for the Refab server's API on the PC's local network.
//
// Every request goes through the pinned transport with the fingerprint from
// pairing, and carries the phone's device credential as a bearer token. The
// credential is never logged, never put in an error message, never sent
// anywhere but the pinned server.

import type { JobId, PrinterId } from '@refab/protocol';
import { baseUrlOf } from '../pairing/qr.ts';
import { APP_SOCKET_PATH } from './pending.ts';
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
import { TransportError } from './transport.ts';
import type { HttpMethod, PinnedSocket, PinnedTransport, SocketHandlers } from './transport.ts';
import type {
  AddPrinterRequest,
  AddPrinterResponse,
  ApiErrorBody,
  ChangeRequest,
  ChangeResponse,
  ClaimRequest,
  ClaimResponse,
  ControlSentResponse,
  DeviceRecord,
  DevicesResponse,
  FileKind,
  FileRecord,
  FileResponse,
  HomeRequest,
  MeResponse,
  PrinterRecord,
  PrinterResponse,
  PrintersResponse,
  PrinterSettingsDoc,
  ScanResponse,
  SecretBody,
  SecretName,
  StopResponse,
  TemperatureRequest,
} from './types.ts';

/** What pairing leaves on the phone (kept in secure storage, pairing/store.ts). */
export interface PairedServer {
  host: string;
  port: number;
  /** The pinned SHA-256 fingerprint of the server's DER certificate. */
  fingerprint: string;
  phoneId: string;
  /** `rfp.<phone_id>.<64 hex>`: a secret. */
  credential: string;
}

/** The server answered with an error. */
export class RefabApiError extends Error {
  readonly status: number;
  readonly code: string;

  constructor(status: number, code: string, message: string) {
    super(message);
    this.name = 'RefabApiError';
    this.status = status;
    this.code = code;
  }

  /** The phone's credential is no longer accepted (removed in the tray). */
  get unpaired(): boolean {
    return this.status === 401;
  }
}

/** The PC did not answer: nearly always, the phone is not on the PC's network. */
export class PcUnreachableError extends Error {
  readonly kind: TransportError['kind'];

  constructor(kind: TransportError['kind']) {
    super(PC_UNREACHABLE_MESSAGE);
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

export const PC_UNREACHABLE_MESSAGE =
  "Can't reach your PC. Your phone must be on the same network (the same Wi-Fi) as the PC running Refab, and the PC must be on with the Refab tray running.";

export const CERTIFICATE_MISMATCH_MESSAGE =
  "The PC answered with a different certificate from the one this phone paired with, so Refab refused to talk to it. If you reinstalled Refab on the PC, pair this phone again from the tray.";

function errorFromTransport(e: unknown): Error {
  if (e instanceof TransportError) {
    return e.kind === 'certificate_mismatch' ? new CertificateMismatchError() : new PcUnreachableError(e.kind);
  }
  return new PcUnreachableError('failed');
}

function parseError(status: number, body: string): RefabApiError {
  try {
    const parsed = JSON.parse(body) as Partial<ApiErrorBody>;
    if (parsed.error && typeof parsed.error.code === 'string') {
      return new RefabApiError(status, parsed.error.code, String(parsed.error.message ?? parsed.error.code));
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

async function exchange<T>(
  transport: PinnedTransport,
  fingerprint: string,
  method: HttpMethod,
  url: string,
  credential: string | undefined,
  body: unknown,
): Promise<T> {
  const headers: Record<string, string> = { Accept: 'application/json' };
  if (credential !== undefined) headers.Authorization = `Bearer ${credential}`;
  let encoded: string | undefined;
  if (body !== undefined) {
    headers['Content-Type'] = 'application/json';
    encoded = JSON.stringify(body);
  }
  let res;
  try {
    res = await transport.request({ method, url, headers, body: encoded, fingerprint });
  } catch (e) {
    throw errorFromTransport(e);
  }
  if (res.status < 200 || res.status >= 300) throw parseError(res.status, res.body);
  if (res.status === 204 || res.body.length === 0) return undefined as T;
  return JSON.parse(res.body) as T;
}

/** `POST /v1/pairing/claim` with the QR code's one-time code, pinned to its fingerprint. */
export async function claimPairing(
  transport: PinnedTransport,
  server: { host: string; port: number; fingerprint: string },
  request: ClaimRequest,
): Promise<ClaimResponse> {
  const url = `${baseUrlOf(server.host, server.port)}/v1/pairing/claim`;
  return exchange<ClaimResponse>(transport, server.fingerprint, 'POST', url, undefined, request);
}

export class RefabClient {
  readonly server: Omit<PairedServer, 'credential'>;
  private readonly transport: PinnedTransport;
  private readonly credential: string;

  constructor(transport: PinnedTransport, paired: PairedServer) {
    this.transport = transport;
    const { credential, ...server } = paired;
    this.server = Object.freeze(server);
    this.credential = credential;
  }

  private url(path: string): string {
    return `${baseUrlOf(this.server.host, this.server.port)}${path}`;
  }

  private call<T>(method: HttpMethod, path: string, body?: unknown): Promise<T> {
    return exchange<T>(this.transport, this.server.fingerprint, method, this.url(path), this.credential, body);
  }

  /** Keeps the credential out of `JSON.stringify` and logs of the client. */
  toJSON(): unknown {
    return { server: this.server };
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

  async listDevices(): Promise<DeviceRecord[]> {
    return (await this.call<DevicesResponse>('GET', '/v1/devices')).devices;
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
   * reads every job; a printer's sheet reads its own jobs not yet final.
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

  /** Human-only: add a printer to a bridge. */
  addPrinter(request: AddPrinterRequest): Promise<AddPrinterResponse> {
    return this.call('POST', '/v1/printers', request);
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

  /** Human-only: a secret, written and never read back. */
  async putSecret(name: SecretName, value: string): Promise<void> {
    const body: SecretBody = { value };
    await this.call('PUT', `/v1/secrets/${seg(name)}`, body);
  }

  /** Human-only. PENDING route. */
  async putAccessCode(printerId: PrinterId, value: string): Promise<void> {
    const body: AccessCodeRequest = { value };
    await this.call('PUT', `/v1/printers/${seg(printerId)}/access-code`, body);
  }

  // --- Files ---------------------------------------------------------------------

  /** `POST /v1/files?kind=…&name=…` with the file's bytes, streamed by the native module. */
  async uploadFile(fileUri: string, name: string, kind: FileKind, contentType: string): Promise<FileRecord> {
    const query = `kind=${encodeURIComponent(kind)}&name=${encodeURIComponent(name)}`;
    let res;
    try {
      res = await this.transport.upload({
        url: this.url(`/v1/files?${query}`),
        headers: { Accept: 'application/json', Authorization: `Bearer ${this.credential}` },
        fileUri,
        contentType,
        fingerprint: this.server.fingerprint,
      });
    } catch (e) {
      throw errorFromTransport(e);
    }
    if (res.status < 200 || res.status >= 300) throw parseError(res.status, res.body);
    return (JSON.parse(res.body) as FileResponse).file;
  }

  // --- The app socket (PENDING) ----------------------------------------------------

  openAppSocket(handlers: SocketHandlers): PinnedSocket {
    const url = this.url(APP_SOCKET_PATH).replace(/^https:/, 'wss:');
    return this.transport.openSocket(
      { url, headers: { Authorization: `Bearer ${this.credential}` }, fingerprint: this.server.fingerprint },
      handlers,
    );
  }
}
