// The PinnedTransport over the RefabPinnedHttp native module. The module is
// passed in, so this runs under Node with a fake one (test/native-transport.test.ts).
// On the device, src/native/platform.ts passes the real module.

import { FINGERPRINT_PATTERN, TransportError } from './transport.ts';
import type {
  PinnedRequest,
  PinnedResponse,
  PinnedSocket,
  PinnedSocketRequest,
  PinnedTransport,
  PinnedUpload,
  SocketHandlers,
  TransportErrorKind,
} from './transport.ts';

export interface NativeSocketEvent {
  socketId: string;
  type: 'open' | 'message' | 'closed' | 'failed';
  text?: string;
  code?: number;
  error?: string;
}

/** What the native module offers (modules/refab-pinned-http/index.ts). */
export interface PinnedHttpNative {
  request(method: string, url: string, headers: Record<string, string>, body: string | null, fingerprint: string): Promise<PinnedResponse>;
  upload(url: string, headers: Record<string, string>, fileUri: string, contentType: string, fingerprint: string): Promise<PinnedResponse>;
  openSocket(socketId: string, url: string, headers: Record<string, string>, fingerprint: string): void;
  sendSocket(socketId: string, text: string): boolean;
  closeSocket(socketId: string): void;
  addListener(event: 'onSocketEvent', listener: (event: NativeSocketEvent) => void): { remove(): void };
}

const ERROR_KINDS: Record<string, TransportErrorKind> = {
  ERR_CERT_MISMATCH: 'certificate_mismatch',
  ERR_UNREACHABLE: 'unreachable',
  ERR_TIMEOUT: 'timeout',
};

/** Maps a native rejection (`{code}`) to a TransportError. Its message never carries the request. */
export function transportErrorOf(e: unknown): TransportError {
  const code = e && typeof e === 'object' ? (e as { code?: unknown }).code : undefined;
  const kind = (typeof code === 'string' && ERROR_KINDS[code]) || 'failed';
  return new TransportError(kind, `The connection to the PC failed (${kind}).`);
}

function checkPinned(fingerprint: string, url: string, scheme: 'https:' | 'wss:'): void {
  if (!FINGERPRINT_PATTERN.test(fingerprint)) throw new TransportError('failed', 'No pinned certificate: refusing to connect.');
  if (!url.startsWith(`${scheme}//`)) throw new TransportError('failed', `Only ${scheme} URLs go to the PC.`);
}

export function createPinnedTransport(native: PinnedHttpNative): PinnedTransport {
  const sockets = new Map<string, SocketHandlers>();
  let next = 0;
  native.addListener('onSocketEvent', event => {
    const handlers = sockets.get(event.socketId);
    if (!handlers) return;
    switch (event.type) {
      case 'open':
        handlers.onOpen();
        return;
      case 'message':
        if (typeof event.text === 'string') handlers.onMessage(event.text);
        return;
      case 'closed':
        sockets.delete(event.socketId);
        handlers.onClose(event.code ?? 1000);
        return;
      case 'failed':
        sockets.delete(event.socketId);
        handlers.onClose(event.code ?? 1006, transportErrorOf({ code: event.error }));
        return;
    }
  });

  return {
    async request(r: PinnedRequest): Promise<PinnedResponse> {
      checkPinned(r.fingerprint, r.url, 'https:');
      try {
        return await native.request(r.method, r.url, r.headers, r.body ?? null, r.fingerprint);
      } catch (e) {
        throw transportErrorOf(e);
      }
    },
    async upload(u: PinnedUpload): Promise<PinnedResponse> {
      checkPinned(u.fingerprint, u.url, 'https:');
      try {
        return await native.upload(u.url, u.headers, u.fileUri, u.contentType, u.fingerprint);
      } catch (e) {
        throw transportErrorOf(e);
      }
    },
    openSocket(r: PinnedSocketRequest, handlers: SocketHandlers): PinnedSocket {
      checkPinned(r.fingerprint, r.url, 'wss:');
      next += 1;
      const socketId = `s${next}`;
      sockets.set(socketId, handlers);
      native.openSocket(socketId, r.url, r.headers, r.fingerprint);
      return {
        send: text => {
          if (sockets.has(socketId)) native.sendSocket(socketId, text);
        },
        close: () => {
          if (sockets.delete(socketId)) native.closeSocket(socketId);
        },
      };
    },
  };
}
