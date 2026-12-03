// A project's `.refab` export (projects.md, "Export and import") comes to the
// phone through the pinned module's bounded download (modules/refab-pinned-http,
// the same client, pin and https-only rule as every call to the PC), streamed
// into a file in the app's own cache folder rather than memory: an archive can
// be large. The share sheet then gets that file; the person chooses where it
// goes. This extends P1-11's downloader (src/capture/downloader.ts) with that
// one call; nothing else downloads.

import { createPinnedDownloader } from '../capture/downloader.ts';
import type { PinnedDownload, PinnedDownloader, PinnedDownloadNative } from '../capture/downloader.ts';
import { transportErrorOf } from './native-transport.ts';
import { FINGERPRINT_PATTERN, TransportError } from './transport.ts';

export interface PinnedFileDownload extends PinnedDownload {
  /** The file's name in the cache folder (the module cleans it again). */
  fileName: string;
}

export interface PinnedFileResult {
  status: number;
  /** The body as text for an answer that is not 2xx (the error code). */
  body: string;
  /** The local `file://` URI, for a 2xx answer. */
  uri: string | null;
  bytes: number;
}

/** The pinned downloader, with downloads to a file. */
export interface PinnedFileDownloader extends PinnedDownloader {
  downloadToFile(request: PinnedFileDownload): Promise<PinnedFileResult>;
}

/** What the native module offers for both kinds of download. */
export interface PinnedFileDownloadNative extends PinnedDownloadNative {
  downloadToFile(url: string, headers: Record<string, string>, fingerprint: string, maxBytes: number, fileName: string): Promise<PinnedFileResult>;
}

export function createPinnedFileDownloader(native: PinnedFileDownloadNative): PinnedFileDownloader {
  return {
    ...createPinnedDownloader(native),
    async downloadToFile(r: PinnedFileDownload): Promise<PinnedFileResult> {
      if (!FINGERPRINT_PATTERN.test(r.fingerprint)) throw new TransportError('failed', 'No pinned certificate: refusing to connect.');
      if (!r.url.startsWith('https://')) throw new TransportError('failed', 'Only https: URLs go to the PC.');
      if (!Number.isInteger(r.maxBytes) || r.maxBytes <= 0) throw new TransportError('failed', 'A download needs a size limit.');
      try {
        const res = await native.downloadToFile(r.url, r.headers, r.fingerprint, r.maxBytes, r.fileName);
        return { status: res.status, body: res.body, uri: res.uri, bytes: res.bytes };
      } catch (e) {
        throw transportErrorOf(e);
      }
    },
  };
}
