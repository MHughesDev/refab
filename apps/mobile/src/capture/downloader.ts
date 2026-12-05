// A bounded binary GET over the pinned module (modules/refab-pinned-http,
// `download`): the same pin and the same https-only rule as every other call
// to the PC (src/api/native-transport.ts). The module is passed in, so this
// runs under Node with a fake one.

import { transportErrorOf } from '../api/native-transport.ts';
import { FINGERPRINT_PATTERN, TransportError } from '../api/transport.ts';

export interface PinnedDownload {
  url: string;
  headers: Record<string, string>;
  fingerprint: string;
  /** A longer body fails (`ERR_TOO_LARGE`) and nothing is kept. */
  maxBytes: number;
}

export interface PinnedDownloadResult {
  status: number;
  /** The body as text for an answer that is not 2xx (the error code). */
  body: string;
  /** The body, base64, for a 2xx answer. */
  base64: string | null;
}

export interface PinnedDownloader {
  download(request: PinnedDownload): Promise<PinnedDownloadResult>;
}

/** What the native module offers for downloads. */
export interface PinnedDownloadNative {
  download(url: string, headers: Record<string, string>, fingerprint: string, maxBytes: number): Promise<{ status: number; body: string; base64: string | null }>;
}

export function createPinnedDownloader(native: PinnedDownloadNative): PinnedDownloader {
  return {
    async download(r: PinnedDownload): Promise<PinnedDownloadResult> {
      if (!FINGERPRINT_PATTERN.test(r.fingerprint)) throw new TransportError('failed', 'No pinned certificate: refusing to connect.');
      if (!r.url.startsWith('https://')) throw new TransportError('failed', 'Only https: URLs go to the PC.');
      if (!Number.isInteger(r.maxBytes) || r.maxBytes <= 0) throw new TransportError('failed', 'A download needs a size limit.');
      try {
        const res = await native.download(r.url, r.headers, r.fingerprint, r.maxBytes);
        return { status: res.status, body: res.body, base64: res.base64 };
      } catch (e) {
        throw transportErrorOf(e);
      }
    },
  };
}
