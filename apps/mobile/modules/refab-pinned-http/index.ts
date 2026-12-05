// JS side of the RefabPinnedHttp Expo module (android/…/RefabPinnedHttpModule.kt).
//
// The native side builds an OkHttp client whose only trust is one
// certificate: the one whose SHA-256 over its DER bytes equals the pinned
// fingerprint. It checks no host name and no chain: the pin is the server's
// identity (safety-policy.md "Phone pairing and agent credentials"). Every
// call the app makes to the PC goes through here; nothing uses the system
// trust store or React Native's fetch for the PC.
//
// Needs a development build (`expo prebuild` / `expo run:android`); Expo Go
// does not include custom native modules.

import { NativeModule, requireNativeModule } from 'expo';

export interface NativeHttpResult {
  status: number;
  body: string;
}

/** A binary GET: base64 of the body for a 2xx answer, else the body as text. */
export interface NativeDownloadResult {
  status: number;
  body: string;
  base64: string | null;
  contentType: string | null;
}

/** A binary GET streamed into the app's cache folder: the file's `file://` URI for a 2xx answer, else the body as text. */
export interface NativeFileDownloadResult {
  status: number;
  body: string;
  uri: string | null;
  bytes: number;
}

export interface NativeSocketEvent {
  socketId: string;
  /** `open`, `message`, `closed` or `failed`. */
  type: 'open' | 'message' | 'closed' | 'failed';
  text?: string;
  code?: number;
  /** For `failed`: `ERR_CERT_MISMATCH`, `ERR_UNREACHABLE`, `ERR_TIMEOUT` or `ERR_FAILED`. */
  error?: string;
}

type Events = {
  onSocketEvent: (event: NativeSocketEvent) => void;
};

declare class RefabPinnedHttpNative extends NativeModule<Events> {
  request(
    method: string,
    url: string,
    headers: Record<string, string>,
    body: string | null,
    fingerprint: string,
  ): Promise<NativeHttpResult>;
  upload(url: string, headers: Record<string, string>, fileUri: string, contentType: string, fingerprint: string): Promise<NativeHttpResult>;
  /** A body longer than `maxBytes` rejects with `ERR_TOO_LARGE`. */
  download(url: string, headers: Record<string, string>, fingerprint: string, maxBytes: number): Promise<NativeDownloadResult>;
  /**
   * The same download, streamed into `<cache>/exports/<fileName>` (the folder
   * emptied first, the name cleaned): a body longer than `maxBytes` rejects
   * with `ERR_TOO_LARGE` and leaves no file.
   */
  downloadToFile(url: string, headers: Record<string, string>, fingerprint: string, maxBytes: number, fileName: string): Promise<NativeFileDownloadResult>;
  openSocket(socketId: string, url: string, headers: Record<string, string>, fingerprint: string): void;
  sendSocket(socketId: string, text: string): boolean;
  closeSocket(socketId: string): void;
}

export default requireNativeModule<RefabPinnedHttpNative>('RefabPinnedHttp');
