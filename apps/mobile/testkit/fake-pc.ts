// A fake Refab server on the PC, behind a fake pinned transport. It answers
// the routes the app uses (the existing ones as services/api does, the
// pending ones as src/api/pending.ts defines them), and records every
// request and every frame the app sends on the app socket: the network spy
// for the human-only tests.
//
// Like the native module, the transport refuses to talk when the server's
// certificate is not the pinned one: nothing reaches the server.

import { createHash } from 'node:crypto';
import type { AppFrame, ServerFrame } from '../src/api/pending.ts';
import { TransportError } from '../src/api/transport.ts';
import type {
  PinnedRequest,
  PinnedResponse,
  PinnedSocket,
  PinnedSocketRequest,
  PinnedTransport,
  PinnedUpload,
  SocketHandlers,
} from '../src/api/transport.ts';
import type { PrinterRecord, PrinterSettingsDoc } from '../src/api/types.ts';
import type { ApprovalRequestRecord, JobRecord } from '../src/api/pending.ts';
import type { SecureStorage } from '../src/pairing/store.ts';

export function sha256Hex(text: string): string {
  return createHash('sha256').update(text).digest('hex');
}

/** The fingerprint of the fake PC's certificate. */
export const PC_FINGERPRINT = sha256Hex('the PC certificate (DER)');
/** Another server's certificate: what an impostor on the Wi-Fi would present. */
export const OTHER_FINGERPRINT = sha256Hex('someone else on the Wi-Fi');
export const PAIRING_CODE = '0123456789abcdef0123456789abcdef';
export const PHONE_ID = 'pho_01TESTPHONE';
export const CREDENTIAL = `rfp.${PHONE_ID}.${'c0'.repeat(32)}`;
export const QR = `refab://pair?v=1&a=192.168.1.20:47101&c=${PAIRING_CODE}&f=${PC_FINGERPRINT}`;
export const NOW_S = 1_900_000_000;
/** The remote link (remote-link.md): the PC's link public key and the link secret `S` the claim answers. */
export const PC_LINK_KEY = 'a1'.repeat(32);
export const LINK_SECRET = '5e'.repeat(32);

export interface RecordedRequest {
  method: string;
  path: string;
  headers: Record<string, string>;
  body?: string;
  /** The fingerprint the app pinned for this request. */
  fingerprint: string;
}

export interface FakeSocket {
  url: string;
  fingerprint: string;
  sent: AppFrame[];
  handlers: SocketHandlers;
  closed: boolean;
}

function printer(id: string, name: string, extra: Partial<PrinterRecord>): PrinterRecord {
  return {
    printer_id: id,
    device_id: 'dev_01PC',
    name,
    driver: 'marlin_usb',
    connection: { kind: 'usb', port: 'COM3' },
    discovery_key: null,
    state: { kind: 'idle' },
    local_settings: { allow_auto_approve: false },
    telemetry: null,
    ...extra,
  };
}

function settings(id: string, mode: 'always_ask' | 'auto_approve', local: boolean): PrinterSettingsDoc {
  return {
    scope: 'printer',
    id,
    version: 3,
    layer: { approval_mode: mode },
    resolved: {
      approval_mode: mode,
      safety: { max_nozzle_c: 260, max_bed_c: 100, require_bed_clear: true },
      auto_approve: { bed_clear_ack: null },
      machine: { max_nozzle_c: 260, max_bed_c: 110 },
    },
    violations: [],
    local: { allow_auto_approve: local },
  };
}

export class FakePc implements PinnedTransport {
  /** The certificate the server presents. */
  certificate = PC_FINGERPRINT;
  /** True: nothing answers (the phone is on another network). */
  unreachable = false;
  /** How the app socket answers: open it, or refuse (no Assistant on this PC yet). */
  socketMode: 'open' | 'refuse' = 'open';
  readonly requests: RecordedRequest[] = [];
  readonly sockets: FakeSocket[] = [];
  readonly uploads: PinnedUpload[] = [];
  private codeUsed = false;
  paired = false;
  /** False: a PC from before the remote link (the claim answers no link keys). */
  remoteLink = true;
  /** W-09: the claim's `remote` (the PC's welcome-screen tick); absent when undefined. */
  pairingRemote: boolean | undefined = undefined;
  /** The `link_key` the phone claimed with, if any. */
  phoneLinkKey: string | undefined;
  /** The install's agent access level (W-10; `GET`/`PUT /v1/agents/access`). */
  agentAccess: 'limited' | 'full' = 'full';
  /** Set to refuse a `PUT /v1/agents/access`. */
  agentAccessError: PinnedResponse | undefined;

  printers: PrinterRecord[] = [
    printer('prn_ender3', 'Ender 3', {
      state: { kind: 'printing' },
      telemetry: { progress_pct: 42, temps: [{ heater: 'nozzle', actual_c: 199.6, target_c: 200 }, { heater: 'bed', actual_c: 60, target_c: 60 }] },
      local_settings: { allow_auto_approve: false },
    }),
    printer('prn_mk4', 'Workshop Mk4', {
      driver: 'octoprint',
      connection: { kind: 'network', host: '192.168.1.40' },
      local_settings: { allow_auto_approve: true },
    }),
  ];
  devices = [{ device_id: 'dev_01PC', name: 'Workshop PC', online: true, last_seen_at: NOW_S - 125, revoked: false, config_version: 7 }];
  settingsDocs: Record<string, PrinterSettingsDoc> = {
    prn_ender3: settings('prn_ender3', 'always_ask', false),
    prn_mk4: settings('prn_mk4', 'auto_approve', true),
  };
  approvals: Record<string, ApprovalRequestRecord> = {
    apr_ender: {
      approval_request_id: 'apr_ender',
      job_id: 'job_cube',
      status: 'pending',
      job_name: '20 mm cube',
      printer_id: 'prn_ender3',
      printer_name: 'Ender 3',
      material: 'PLA',
      nozzle_c: 200,
      bed_c: 60,
      estimated_s: 2700,
      requested_by: { kind: 'agent', name: 'Refab Assistant' },
      bed_clear_required: true,
    },
    apr_mk4: {
      approval_request_id: 'apr_mk4',
      job_id: 'job_clip',
      status: 'pending',
      job_name: 'Cable clip',
      printer_id: 'prn_mk4',
      printer_name: 'Workshop Mk4',
      material: 'PETG',
      nozzle_c: 240,
      bed_c: 80,
      estimated_s: 900,
      requested_by: { kind: 'agent', name: 'Claude Desktop' },
      bed_clear_required: false,
    },
  };
  jobs: Record<string, JobRecord> = {
    job_cube: { job_id: 'job_cube', name: '20 mm cube', printer_id: 'prn_ender3', printer_name: 'Ender 3', state: 'printing' },
  };

  // --- The transport -----------------------------------------------------------

  private gate(fingerprint: string): void {
    if (this.unreachable) throw new TransportError('unreachable', 'no route to host');
    if (fingerprint !== this.certificate) throw new TransportError('certificate_mismatch', 'certificate does not match the pin');
  }

  async request(r: PinnedRequest): Promise<PinnedResponse> {
    this.gate(r.fingerprint);
    const url = new URL(r.url);
    this.requests.push({ method: r.method, path: url.pathname + url.search, headers: { ...r.headers }, body: r.body, fingerprint: r.fingerprint });
    return this.route(r.method, url.pathname, r.headers, r.body);
  }

  async upload(u: PinnedUpload): Promise<PinnedResponse> {
    this.gate(u.fingerprint);
    const url = new URL(u.url);
    this.requests.push({ method: 'POST', path: url.pathname + url.search, headers: { ...u.headers }, fingerprint: u.fingerprint });
    this.uploads.push(u);
    if (!this.authorized(u.headers)) return json(401, { error: { code: 'unauthenticated', message: 'no' } });
    const name = url.searchParams.get('name') ?? 'file';
    return json(201, {
      file: { file_id: 'fil_01UPLOAD', kind: url.searchParams.get('kind'), name, content_type: u.contentType, size_bytes: 1234, sha256: sha256Hex(name) },
    });
  }

  openSocket(r: PinnedSocketRequest, handlers: SocketHandlers): PinnedSocket {
    const socket: FakeSocket = { url: r.url, fingerprint: r.fingerprint, sent: [], handlers, closed: false };
    this.sockets.push(socket);
    setImmediate(() => {
      try {
        this.gate(r.fingerprint);
      } catch (e) {
        socket.closed = true;
        handlers.onClose(1006, e as TransportError);
        return;
      }
      if (!this.authorized(r.headers) || this.socketMode === 'refuse') {
        socket.closed = true;
        handlers.onClose(1006, new TransportError('failed', 'upgrade refused'));
        return;
      }
      handlers.onOpen();
    });
    return {
      send: text => {
        if (!socket.closed) socket.sent.push(JSON.parse(text) as AppFrame);
      },
      close: () => {
        socket.closed = true;
      },
    };
  }

  // --- Server-side helpers for tests ----------------------------------------------

  /** The open app socket, if any. */
  get socket(): FakeSocket | undefined {
    return [...this.sockets].reverse().find(s => !s.closed);
  }

  /** Every frame the app sent on any app socket. */
  get framesFromApp(): AppFrame[] {
    return this.sockets.flatMap(s => s.sent);
  }

  /** The server sends a frame on the open app socket. */
  push(frame: ServerFrame): void {
    const s = this.socket;
    if (!s) throw new Error('no open app socket');
    s.handlers.onMessage(JSON.stringify(frame));
  }

  /** Requests that change something (not GET). */
  get actions(): RecordedRequest[] {
    return this.requests.filter(r => r.method !== 'GET');
  }

  private authorized(headers: Record<string, string>): boolean {
    return this.paired && headers.Authorization === `Bearer ${CREDENTIAL}`;
  }

  private route(method: string, path: string, headers: Record<string, string>, body?: string): PinnedResponse {
    if (method === 'POST' && path === '/v1/pairing/claim') {
      const req = JSON.parse(body ?? '{}') as { code?: string; name?: string; link_key?: string };
      if (this.codeUsed || req.code !== PAIRING_CODE) return json(403, { error: { code: 'invalid_code', message: 'invalid code' } });
      this.codeUsed = true;
      this.paired = true;
      if (this.remoteLink && typeof req.link_key === 'string' && /^[0-9a-f]{64}$/.test(req.link_key)) {
        this.phoneLinkKey = req.link_key;
        const remote = this.pairingRemote === undefined ? {} : { remote: this.pairingRemote };
        return json(201, { phone_id: PHONE_ID, credential: CREDENTIAL, pc_link_key: PC_LINK_KEY, link_secret: LINK_SECRET, ...remote });
      }
      return json(201, { phone_id: PHONE_ID, credential: CREDENTIAL });
    }
    if (!this.authorized(headers)) return json(401, { error: { code: 'unauthenticated', message: 'a credential is required' } });
    const m = (re: RegExp): RegExpExecArray | null => re.exec(path);
    let p: RegExpExecArray | null;
    if (method === 'GET' && path === '/v1/me') {
      return json(200, { kind: 'person', via: 'phone', phone_id: PHONE_ID, install_id: 'ins_01', user_id: 'usr_01PHONE' });
    }
    if (method === 'GET' && path === '/v1/printers') return json(200, { printers: this.printers });
    if (method === 'GET' && path === '/v1/devices') return json(200, { devices: this.devices });
    if (method === 'GET' && (p = m(/^\/v1\/printers\/([^/]+)$/))) {
      const found = this.printers.find(x => x.printer_id === p![1]);
      return found ? json(200, { printer: found }) : json(404, { error: { code: 'not_found', message: 'printer' } });
    }
    if (method === 'GET' && (p = m(/^\/v1\/settings\/printer\/([^/]+)$/))) {
      const doc = this.settingsDocs[p[1]];
      return doc ? json(200, doc) : json(404, { error: { code: 'not_found', message: 'printer' } });
    }
    if (method === 'PATCH' && (p = m(/^\/v1\/settings\/printer\/([^/]+)$/))) {
      return json(200, { settings: this.settingsDocs[p[1]] });
    }
    if (method === 'GET' && (p = m(/^\/v1\/approvals\/([^/]+)$/))) {
      const a = this.approvals[p[1]];
      return a ? json(200, { approval_request: a }) : json(404, { error: { code: 'not_found', message: 'approval' } });
    }
    if (method === 'GET' && (p = m(/^\/v1\/jobs\/([^/]+)$/))) {
      const j = this.jobs[p[1]];
      return j ? json(200, { job: j }) : json(404, { error: { code: 'not_found', message: 'job' } });
    }
    if (method === 'POST' && m(/^\/v1\/jobs\/[^/]+\/(approve|deny|bed-clear|cancel)$/)) return json(200, { ok: true });
    if (method === 'POST' && m(/^\/v1\/printers\/[^/]+\/stop$/)) return json(202, { sent: 'printer.emergency_stop' });
    if (method === 'POST' && path === '/v1/kill-switch') return json(200, { engaged: true });
    if (method === 'GET' && path === '/v1/agents/access') return json(200, { access: this.agentAccess });
    if (method === 'PUT' && path === '/v1/agents/access') {
      if (this.agentAccessError) return this.agentAccessError;
      const { access } = JSON.parse(body ?? '{}') as { access?: unknown };
      if (access !== 'limited' && access !== 'full') return json(400, { error: { code: 'bad_request', message: 'access is limited or full' } });
      this.agentAccess = access;
      return json(200, { access });
    }
    if (method === 'PUT' && path === '/v1/secrets/model-api-key') return { status: 204, body: '' };
    if (method === 'PUT' && m(/^\/v1\/printers\/[^/]+\/access-code$/)) return { status: 204, body: '' };
    return json(404, { error: { code: 'not_found', message: `${method} ${path}` } });
  }
}

function json(status: number, value: unknown): PinnedResponse {
  return { status, body: JSON.stringify(value) };
}

/** An in-memory expo-secure-store. */
export class MemoryStorage implements SecureStorage {
  readonly items = new Map<string, string>();

  async getItemAsync(key: string): Promise<string | null> {
    return this.items.get(key) ?? null;
  }
  async setItemAsync(key: string, value: string): Promise<void> {
    this.items.set(key, value);
  }
  async deleteItemAsync(key: string): Promise<void> {
    this.items.delete(key);
  }
}
