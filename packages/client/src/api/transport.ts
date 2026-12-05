// How the client reaches the Refab server: an injected transport
// (desktop-app.md, "How the window reaches the server"). The client hands it
// a method, an API path (`/v1/printers`), headers and a JSON body; the
// transport adds the server's address and the credential, and answers with
// the status and the body. The client never holds the address or the
// credential, and imports nothing platform-specific.
//
// - The phone (apps/mobile/src/api/client.ts): the pinned HTTPS client, the
//   paired PC's address and the phone's credential as a bearer token.
// - The Windows window (W-03): a transport that calls the app's Tauri
//   commands, so the tray credential stays in Rust and never enters the web
//   view; a human-only action carries the press's user activation there.
// - Tests and other hosts: `createFetchTransport` over an injected `fetch`.

export type HttpMethod = 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE';

export interface ApiRequest {
  method: HttpMethod;
  /** The API path with its query, from the server's root: `/v1/jobs?active_only=true`. */
  path: string;
  headers: Record<string, string>;
  /** A JSON body, already encoded. */
  body?: string;
}

export interface ApiResponse {
  status: number;
  body: string;
}

/** Sends one request to the server. Throws a TransportError when no HTTP answer came. */
export interface ApiTransport {
  request(request: ApiRequest): Promise<ApiResponse>;
}

/**
 * Why a call never got an HTTP answer.
 * - `certificate_mismatch`: the server's certificate is not the pinned one.
 * - `unreachable`: no connection (wrong network, PC off, address changed).
 * - `timeout`: connected or connecting, no answer in time.
 * - `failed`: anything else below HTTP.
 * - `no_path`: the phone's local address did not answer and its away-from-home
 *   link found no path either (remote-link.md, "The phone").
 */
export type TransportErrorKind = 'certificate_mismatch' | 'unreachable' | 'timeout' | 'failed' | 'no_path';

export class TransportError extends Error {
  readonly kind: TransportErrorKind;

  constructor(kind: TransportErrorKind, message: string) {
    super(message);
    this.name = 'TransportError';
    this.kind = kind;
  }
}

/** The part of `fetch` the client needs, so no platform's types are required. */
export type FetchLike = (
  url: string,
  init: { method: string; headers: Record<string, string>; body?: string },
) => Promise<{ status: number; text(): Promise<string> }>;

/**
 * A transport over an injected `fetch`: `baseUrl` (no trailing slash) plus
 * the path, and the credential, when given, as a bearer token. A rejected
 * `fetch` becomes `TransportError('unreachable')`, whose message carries
 * neither the URL nor the credential.
 */
export function createFetchTransport(options: { fetch: FetchLike; baseUrl: string; credential?: string }): ApiTransport {
  const { fetch: send, baseUrl, credential } = options;
  return {
    async request(r: ApiRequest): Promise<ApiResponse> {
      const headers = credential !== undefined ? { ...r.headers, Authorization: `Bearer ${credential}` } : { ...r.headers };
      try {
        const res = await send(`${baseUrl}${r.path}`, { method: r.method, headers, body: r.body });
        return { status: res.status, body: await res.text() };
      } catch {
        throw new TransportError('unreachable', 'The connection to the PC failed (unreachable).');
      }
    },
  };
}
