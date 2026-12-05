// The phone's client for the Refab server's API on the PC's local network:
// the shared typed client (@refab/client, ADR-0035) over the pinned
// transport, plus what only the phone does (uploading a local file, the app
// socket).
//
// Every request goes through the pinned transport with the fingerprint from
// pairing, and carries the phone's device credential as a bearer token. The
// credential is never logged, never put in an error message, never sent
// anywhere but the pinned server.

import { errorFromTransport, parseError, RefabApi, requestJson } from '@refab/client/api/client';
import type { ApiTransport } from '@refab/client/api/transport';
import { baseUrlOf } from '../pairing/qr.ts';
import { APP_SOCKET_PATH } from './pending.ts';
import type { PinnedSocket, PinnedTransport, SocketHandlers } from './transport.ts';
import type { FileKind, FileRecord, FileResponse, LinkClaimRequest, LinkClaimResponse } from './types.ts';
import type { PinnedDownloader } from '../capture/downloader.ts';
import type { PinnedFileDownloader } from './file-download.ts';
import type { PairedLink } from '../link/path.ts';

export {
  CERTIFICATE_MISMATCH_MESSAGE,
  CertificateMismatchError,
  LINK_UNREACHABLE_MESSAGE,
  PC_UNREACHABLE_MESSAGE,
  PcUnreachableError,
  RefabApiError,
} from '@refab/client/api/client';

/** What pairing leaves on the phone (kept in secure storage, pairing/store.ts). */
export interface PairedServer {
  host: string;
  port: number;
  /** The pinned SHA-256 fingerprint of the server's DER certificate. */
  fingerprint: string;
  phoneId: string;
  /** `rfp.<phone_id>.<64 hex>`: a secret. */
  credential: string;
  /** The remote link's keys and secret (remote-link.md), when the PC gave them at the claim: secrets. */
  link?: PairedLink;
  /**
   * Paired with the PC's welcome-screen tick `Also let this phone reach
   * Refab away from home` (W-09): the claim answered `remote: true`. Not a
   * secret; shown only.
   */
  awayFromHome?: boolean;
}

/** The shared client's transport over the pinned one: the paired PC's address, its fingerprint and, once paired, the credential. */
function pinnedApiTransport(
  transport: PinnedTransport,
  server: { host: string; port: number; fingerprint: string },
  credential: string | undefined,
): ApiTransport {
  const base = baseUrlOf(server.host, server.port);
  return {
    request: r =>
      transport.request({
        method: r.method,
        url: `${base}${r.path}`,
        headers: credential !== undefined ? { ...r.headers, Authorization: `Bearer ${credential}` } : r.headers,
        body: r.body,
        fingerprint: server.fingerprint,
      }),
  };
}

/** `POST /v1/pairing/claim` with the QR code's one-time code, pinned to its fingerprint. */
export async function claimPairing(
  transport: PinnedTransport,
  server: { host: string; port: number; fingerprint: string },
  request: LinkClaimRequest,
): Promise<LinkClaimResponse> {
  return requestJson<LinkClaimResponse>(pinnedApiTransport(transport, server, undefined), 'POST', '/v1/pairing/claim', request);
}

/** The install's one agent access level (ADR-0059). */
export type AgentAccessLevel = 'limited' | 'full';

export class RefabClient extends RefabApi {
  readonly server: Omit<PairedServer, 'credential' | 'link' | 'awayFromHome'>;
  private readonly pinned: PinnedTransport;
  private readonly credential: string;

  constructor(transport: PinnedTransport, paired: PairedServer) {
    // The link's keys stay out of the client: they are only for starting the link.
    const { credential, link: _link, awayFromHome: _away, ...server } = paired;
    super(pinnedApiTransport(transport, server, credential));
    this.pinned = transport;
    this.server = Object.freeze(server);
    this.credential = credential;
  }

  private url(path: string): string {
    return `${baseUrlOf(this.server.host, this.server.port)}${path}`;
  }

  /** Keeps the credential out of `JSON.stringify` and logs of the client. */
  override toJSON(): unknown {
    return { server: this.server };
  }

  // --- Files ---------------------------------------------------------------------

  /** `POST /v1/files?kind=…&name=…` with the file's bytes, streamed by the native module. */
  async uploadFile(fileUri: string, name: string, kind: FileKind, contentType: string): Promise<FileRecord> {
    const query = `kind=${encodeURIComponent(kind)}&name=${encodeURIComponent(name)}`;
    let res;
    try {
      res = await this.pinned.upload({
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

  // --- Binary downloads, over the pinned module only -------------------------------

  /** A bounded binary GET (a photo, a render), as base64; through P1-11's pinned downloader. */
  async downloadBase64(downloader: PinnedDownloader, path: string, maxBytes: number): Promise<string> {
    let res;
    try {
      res = await downloader.download({ url: this.url(path), headers: { Authorization: `Bearer ${this.credential}` }, fingerprint: this.server.fingerprint, maxBytes });
    } catch (e) {
      throw errorFromTransport(e);
    }
    if (res.status < 200 || res.status >= 300 || res.base64 === null) throw parseError(res.status, res.body);
    return res.base64;
  }

  /** A bounded binary GET streamed into a file in the app's cache folder (a project's export). */
  async downloadToFile(downloader: PinnedFileDownloader, path: string, fileName: string, maxBytes: number): Promise<{ uri: string; bytes: number }> {
    let res;
    try {
      res = await downloader.downloadToFile({
        url: this.url(path),
        headers: { Authorization: `Bearer ${this.credential}` },
        fingerprint: this.server.fingerprint,
        maxBytes,
        fileName,
      });
    } catch (e) {
      throw errorFromTransport(e);
    }
    if (res.status < 200 || res.status >= 300 || res.uri === null) throw parseError(res.status, res.body);
    return { uri: res.uri, bytes: res.bytes };
  }

  // --- Agent access (W-10; ADR-0059) -----------------------------------------------

  /** `GET /v1/agents/access`: the install's agent access level (a person only). */
  async getAgentAccess(): Promise<AgentAccessLevel> {
    return (await this.call<{ access: AgentAccessLevel }>('GET', '/v1/agents/access')).access;
  }

  /**
   * `PUT /v1/agents/access` `{"access"}`: a person's own tap on Settings ›
   * Agent access, never an agent's (the server answers an agent's
   * credential `403 human_only`). Answers the level now.
   */
  async setAgentAccess(access: AgentAccessLevel): Promise<AgentAccessLevel> {
    return (await this.call<{ access: AgentAccessLevel }>('PUT', '/v1/agents/access', { access })).access;
  }

  // --- The app socket (PENDING) ----------------------------------------------------

  openAppSocket(handlers: SocketHandlers): PinnedSocket {
    const url = this.url(APP_SOCKET_PATH).replace(/^https:/, 'wss:');
    return this.pinned.openSocket(
      { url, headers: { Authorization: `Bearer ${this.credential}` }, fingerprint: this.server.fingerprint },
      handlers,
    );
  }
}
