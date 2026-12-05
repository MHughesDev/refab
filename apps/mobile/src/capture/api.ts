// The design cards' API (the renderer's `DesignApi`) over the person's paired
// connection: every call goes through the pinned transport, to the paired PC
// only, with the phone's device credential (jobs-api.md, "Designs").
//
// Photos are streamed from the phone's own file by the pinned module's
// upload; they never pass through the app socket or the Assistant. Binary
// answers (the GLB, a piece's STL, a render, the scale card's PDF) come
// through the pinned module's bounded download.

import { errorFromTransport, parseError, requestJson } from '@refab/client/api/client';
import type { ApiTransport, HttpMethod } from '@refab/client/api/transport';
import type { CapturedPhoto, DesignApi, DesignInfo, DesignVersionInfo, Paper, PhotoInfo } from '#a2ui';
import type { PairedServer } from '../api/client.ts';
import type { PinnedTransport } from '../api/transport.ts';
import { baseUrlOf } from '../pairing/qr.ts';
import { base64ToBytes } from './base64.ts';
import type { PinnedDownloader } from './downloader.ts';

/** The largest render or scale card PDF the cards download. */
export const SMALL_FILE_MAX_BYTES = 8 * 1024 * 1024;

function seg(id: string): string {
  return encodeURIComponent(id);
}

/** Only a photo the camera wrote on this phone is sent: a local file. */
function isLocalFile(uri: string): boolean {
  return uri.startsWith('file://') || uri.startsWith('content://');
}

export class RefabDesignApi implements DesignApi {
  private readonly pinned: PinnedTransport;
  private readonly downloader: PinnedDownloader;
  private readonly server: Omit<PairedServer, 'credential'>;
  private readonly credential: string;
  private readonly json: ApiTransport;

  constructor(pinned: PinnedTransport, downloader: PinnedDownloader, paired: PairedServer) {
    const { credential, ...server } = paired;
    this.pinned = pinned;
    this.downloader = downloader;
    this.server = Object.freeze(server);
    this.credential = credential;
    this.json = {
      request: r =>
        pinned.request({
          method: r.method,
          url: this.url(r.path),
          headers: { ...r.headers, Authorization: `Bearer ${credential}` },
          body: r.body,
          fingerprint: server.fingerprint,
        }),
    };
  }

  /** Keeps the credential out of `JSON.stringify` and logs. */
  toJSON(): unknown {
    return { server: this.server };
  }

  private url(path: string): string {
    return `${baseUrlOf(this.server.host, this.server.port)}${path}`;
  }

  private call<T>(method: HttpMethod, path: string, body?: unknown): Promise<T> {
    return requestJson<T>(this.json, method, path, body);
  }

  private async download(path: string, maxBytes: number): Promise<string> {
    let res;
    try {
      res = await this.downloader.download({
        url: this.url(path),
        headers: { Authorization: `Bearer ${this.credential}` },
        fingerprint: this.server.fingerprint,
        maxBytes,
      });
    } catch (e) {
      throw errorFromTransport(e);
    }
    if (res.status < 200 || res.status >= 300 || res.base64 === null) throw parseError(res.status, res.body);
    return res.base64;
  }

  // --- Reads ---------------------------------------------------------------------

  getDesign(designId: string): Promise<{ design: DesignInfo; version: DesignVersionInfo | null }> {
    return this.call('GET', `/v1/designs/${seg(designId)}`);
  }

  async getDesignVersion(versionId: string): Promise<DesignVersionInfo> {
    return (await this.call<{ version: DesignVersionInfo }>('GET', `/v1/design-versions/${seg(versionId)}`)).version;
  }

  async listPhotos(designId: string): Promise<PhotoInfo[]> {
    return (await this.call<{ photos: PhotoInfo[] }>('GET', `/v1/designs/${seg(designId)}/photos`)).photos;
  }

  async hasFinishedCapture(): Promise<boolean> {
    const { designs } = await this.call<{ designs: DesignInfo[] }>('GET', '/v1/designs?state=all&limit=200');
    return designs.some(d => d.source === 'photos' && typeof d.capture?.scale_bar_mm === 'number');
  }

  async fileBytes(fileId: string, maxBytes: number): Promise<Uint8Array> {
    return base64ToBytes(await this.download(`/v1/files/${seg(fileId)}/content`, maxBytes));
  }

  async renderUri(fileId: string): Promise<string> {
    return `data:image/png;base64,${await this.download(`/v1/files/${seg(fileId)}/content`, SMALL_FILE_MAX_BYTES)}`;
  }

  scaleCardPdf(paper: Paper): Promise<string> {
    if (paper !== 'a4' && paper !== 'letter') return Promise.reject(new Error('Unknown paper size.'));
    return this.download(`/v1/scale-card.pdf?paper=${paper}`, SMALL_FILE_MAX_BYTES);
  }

  // --- The person's changes (HumanOnlyGate only) -----------------------------------

  async uploadPhoto(designId: string, photo: CapturedPhoto): Promise<PhotoInfo> {
    if (!isLocalFile(photo.uri)) throw new Error('Only a photo taken on this phone is sent.');
    let res;
    try {
      res = await this.pinned.upload({
        url: this.url(`/v1/designs/${seg(designId)}/photos`),
        headers: { Accept: 'application/json', Authorization: `Bearer ${this.credential}` },
        fileUri: photo.uri,
        contentType: 'image/jpeg',
        fingerprint: this.server.fingerprint,
      });
    } catch (e) {
      throw errorFromTransport(e);
    }
    if (res.status < 200 || res.status >= 300) throw parseError(res.status, res.body);
    return (JSON.parse(res.body) as { photo: PhotoInfo }).photo;
  }

  async removePhoto(designId: string, fileId: string): Promise<void> {
    await this.call('DELETE', `/v1/designs/${seg(designId)}/photos/${seg(fileId)}`);
  }

  async finishCapture(designId: string, scaleBarMm: number): Promise<void> {
    await this.call('POST', `/v1/designs/${seg(designId)}/capture/finish`, { scale_bar_mm: scaleBarMm });
  }

  async approveDesign(versionId: string): Promise<void> {
    await this.call('POST', `/v1/design-versions/${seg(versionId)}/approve`, {});
  }
}
