// The only way the app talks to the PC: HTTPS and a WebSocket over a
// client that trusts exactly one certificate, the one whose SHA-256 (of its
// DER encoding) is the pinned fingerprint (safety-policy.md "Phone pairing
// and agent credentials"). There is no default-trust path: every call takes
// the fingerprint, and the native module refuses a call without one.
//
// On the device this is our own Expo module (modules/refab-pinned-http,
// Kotlin, OkHttp); tests use a fake.

/** 64 lower-case hex characters: SHA-256 of the server certificate's DER bytes. */
export type CertificateFingerprint = string;

export const FINGERPRINT_PATTERN = /^[0-9a-f]{64}$/;

export type HttpMethod = 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE';

export interface PinnedRequest {
  method: HttpMethod;
  url: string;
  headers: Record<string, string>;
  /** A JSON body, already encoded. */
  body?: string;
  fingerprint: CertificateFingerprint;
}

/** Sends a local file (a `content://` or `file://` URI) as the request body. */
export interface PinnedUpload {
  url: string;
  headers: Record<string, string>;
  fileUri: string;
  contentType: string;
  fingerprint: CertificateFingerprint;
}

export interface PinnedResponse {
  status: number;
  body: string;
}

export interface PinnedSocketRequest {
  url: string;
  headers: Record<string, string>;
  fingerprint: CertificateFingerprint;
}

export interface SocketHandlers {
  onOpen(): void;
  onMessage(text: string): void;
  /** The socket closed; `failure` is set when it failed rather than closed cleanly. */
  onClose(code: number, failure?: TransportError): void;
}

export interface PinnedSocket {
  send(text: string): void;
  close(): void;
}

export interface PinnedTransport {
  request(request: PinnedRequest): Promise<PinnedResponse>;
  upload(upload: PinnedUpload): Promise<PinnedResponse>;
  openSocket(request: PinnedSocketRequest, handlers: SocketHandlers): PinnedSocket;
}

/**
 * Why a call never got an HTTP answer.
 * - `certificate_mismatch`: the server's certificate is not the pinned one.
 * - `unreachable`: no connection (wrong network, PC off, address changed).
 * - `timeout`: connected or connecting, no answer in time.
 * - `failed`: anything else below HTTP.
 */
export type TransportErrorKind = 'certificate_mismatch' | 'unreachable' | 'timeout' | 'failed';

export class TransportError extends Error {
  readonly kind: TransportErrorKind;

  constructor(kind: TransportErrorKind, message: string) {
    super(message);
    this.name = 'TransportError';
    this.kind = kind;
  }
}
