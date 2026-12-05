// Which path to the PC (remote-link.md, "The phone", "Which path"): the PC's
// local address first, answered within 1.5 s; if it does not answer and the
// phone was paired with link keys, the remote link, whose loopback port the
// same pinned HTTPS client connects to. The pin and the credential are the
// same on both paths; only the address in the URL changes, and the TLS host
// check is by pin only, as on the local network.
//
// The choice is made again when the phone's network changes, and when a call
// on the chosen path cannot connect.

import { TransportError } from '../api/transport.ts';
import type { PinnedRequest, PinnedResponse, PinnedSocket, PinnedSocketRequest, PinnedTransport, PinnedUpload, SocketHandlers } from '../api/transport.ts';
import type { PinnedFileDownload, PinnedFileDownloader, PinnedFileResult } from '../api/file-download.ts';
import type { PinnedDownload, PinnedDownloadResult } from '../capture/downloader.ts';
import { baseUrlOf } from '../pairing/qr.ts';
import { STUN_SERVERS } from './native.ts';
import type { LinkStatus, RemoteLinkNative } from './native.ts';

/** How long the PC's local address has to answer (remote-link.md). */
export const LOCAL_PROBE_MS = 1500;
/** How long the link may take: its 15 s of knocks and handshakes, plus the lookups. */
export const LINK_SETTLE_MS = 40_000;

/** The link keys and `S` from pairing (secure storage only). */
export interface PairedLink {
  /** The phone's Ed25519 seed: a secret. */
  phoneSeed: string;
  /** The PC's Ed25519 public key. */
  pcLinkKey: string;
  /** The link secret `S`: a secret. */
  linkSecret: string;
}

export type Route = { kind: 'local' } | { kind: 'remote'; port: number };

/** What the connection status shows. */
export type PathState = 'choosing' | 'local' | 'remote' | 'unreachable' | 'link_unreachable';

export interface PathOptions {
  /** The pinned transport, untouched. */
  transport: PinnedTransport;
  server: { host: string; port: number; fingerprint: string; credential: string };
  /** The link, when the phone has link keys and the module. */
  link?: { native: RemoteLinkNative; keys: PairedLink };
  /** A timer (tests pass a fake one). */
  sleep?: (ms: number) => Promise<void>;
}

const realSleep = (ms: number): Promise<void> => new Promise(resolve => setTimeout(resolve, ms));

export class PathChooser {
  private readonly options: PathOptions;
  private readonly sleep: (ms: number) => Promise<void>;
  private route: Route | undefined;
  private choosing: Promise<Route> | undefined;
  private current: PathState = 'choosing';
  private readonly listeners = new Set<() => void>();
  private generation = 0;
  readonly localOrigin: string;

  constructor(options: PathOptions) {
    this.options = options;
    this.sleep = options.sleep ?? realSleep;
    this.localOrigin = baseUrlOf(options.server.host, options.server.port);
  }

  /** Keeps the keys out of `JSON.stringify` and logs. */
  toJSON(): unknown {
    return { state: this.current };
  }

  state(): PathState {
    return this.current;
  }

  subscribe(listener: () => void): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  private set(state: PathState): void {
    if (state === this.current) return;
    this.current = state;
    for (const l of this.listeners) l();
  }

  /** The route to use now, choosing one if there is none. Rejects when neither path works. */
  routeNow(): Promise<Route> {
    if (this.route) return Promise.resolve(this.route);
    this.choosing ??= this.choose().finally(() => {
      this.choosing = undefined;
    });
    return this.choosing;
  }

  /** A call on `failed` could not connect: choose again next time. */
  invalidate(failed: Route): void {
    if (this.route && sameRoute(this.route, failed)) this.route = undefined;
  }

  /** The phone's network changed (the module's callback): choose again, local first. */
  networkChanged(): void {
    this.route = undefined;
  }

  /** Stop the link (the app goes away). */
  dispose(): void {
    this.generation += 1;
    this.route = undefined;
    this.options.link?.native.stop();
  }

  private async choose(): Promise<Route> {
    const generation = this.generation;
    if (await this.localAnswers()) {
      if (this.options.link && this.current === 'remote') this.options.link.native.stop();
      this.route = { kind: 'local' };
      this.set('local');
      return this.route;
    }
    const link = this.options.link;
    if (!link) {
      this.set('unreachable');
      throw new TransportError('unreachable', 'The PC did not answer.');
    }
    let port: number;
    let status: LinkStatus;
    try {
      port = await link.native.start({ ...link.keys, stunServers: STUN_SERVERS });
      status = await link.native.awaitSettled(LINK_SETTLE_MS);
    } catch {
      status = { state: 'unreachable' };
      port = 0;
    }
    if (generation !== this.generation) throw new TransportError('failed', 'The link was stopped.');
    if (status.state !== 'connected' || !Number.isInteger(port) || port <= 0 || port > 65535) {
      link.native.stop();
      this.set('link_unreachable');
      throw new TransportError('unreachable', 'No path to the PC from this network.');
    }
    this.route = { kind: 'remote', port };
    this.set('remote');
    return this.route;
  }

  /** Does the PC's local address answer within 1.5 s? Any HTTP answer counts, and so does a certificate mismatch (reported by the call itself). */
  private async localAnswers(): Promise<boolean> {
    const { transport, server } = this.options;
    const probe = transport
      .request({
        method: 'GET',
        url: `${this.localOrigin}/healthz`,
        headers: { Accept: 'application/json', Authorization: `Bearer ${server.credential}` },
        fingerprint: server.fingerprint,
      })
      .then(
        () => true,
        (e: unknown) => e instanceof TransportError && e.kind === 'certificate_mismatch',
      );
    return Promise.race([probe, this.sleep(LOCAL_PROBE_MS).then(() => false)]);
  }

  /** `url` (on the PC's local origin) for `route`. */
  rewrite(url: string, route: Route): string {
    if (route.kind === 'local') return url;
    const remote = `https://127.0.0.1:${route.port}`;
    if (url.startsWith(this.localOrigin)) return remote + url.slice(this.localOrigin.length);
    const wssLocal = this.localOrigin.replace(/^https:/, 'wss:');
    if (url.startsWith(wssLocal)) return remote.replace(/^https:/, 'wss:') + url.slice(wssLocal.length);
    // Not the paired PC's URL: never rewritten, never sent over the link.
    throw new TransportError('failed', 'Only the paired PC is reached over the link.');
  }

  /**
   * Runs `send` on the current route. A call that could not connect is
   * retried once on a newly chosen route (nothing reached the PC); any other
   * transport failure but a certificate mismatch makes the next call choose
   * again, without a retry (the request may have reached the PC).
   */
  async via<T>(url: string, send: (url: string) => Promise<T>): Promise<T> {
    const route = await this.routeNow();
    try {
      return await send(this.rewrite(url, route));
    } catch (e) {
      if (!(e instanceof TransportError)) throw e;
      if (e.kind === 'unreachable') {
        this.invalidate(route);
        const next = await this.routeNow();
        // Retried only on a route chosen anew (the link restarted, or home answered).
        if (next === route) throw e;
        return send(this.rewrite(url, next));
      }
      if (e.kind !== 'certificate_mismatch') this.invalidate(route);
      throw e;
    }
  }
}

function sameRoute(a: Route, b: Route): boolean {
  return a.kind === b.kind && (a.kind === 'local' || (b.kind === 'remote' && a.port === b.port));
}

/** The pinned transport over the chosen path. */
export function routedTransport(base: PinnedTransport, chooser: PathChooser): PinnedTransport {
  return {
    request: (r: PinnedRequest): Promise<PinnedResponse> => chooser.via(r.url, url => base.request({ ...r, url })),
    upload: (u: PinnedUpload): Promise<PinnedResponse> => chooser.via(u.url, url => base.upload({ ...u, url })),
    openSocket(r: PinnedSocketRequest, handlers: SocketHandlers): PinnedSocket {
      let inner: PinnedSocket | undefined;
      let closed = false;
      chooser.routeNow().then(
        route => {
          if (closed) return;
          let url: string;
          try {
            url = chooser.rewrite(r.url, route);
          } catch (e) {
            handlers.onClose(1006, e as TransportError);
            return;
          }
          inner = base.openSocket({ ...r, url }, {
            onOpen: () => handlers.onOpen(),
            onMessage: text => handlers.onMessage(text),
            onClose: (code, failure) => {
              if (failure && failure.kind !== 'certificate_mismatch') chooser.invalidate(route);
              handlers.onClose(code, failure);
            },
          });
        },
        (e: unknown) => {
          if (!closed) handlers.onClose(1006, e instanceof TransportError ? e : new TransportError('unreachable', 'No path to the PC.'));
        },
      );
      return {
        send: text => inner?.send(text),
        close: () => {
          closed = true;
          inner?.close();
        },
      };
    },
  };
}

/** The pinned downloads over the chosen path. */
export function routedDownloader(base: PinnedFileDownloader, chooser: PathChooser): PinnedFileDownloader {
  return {
    download: (r: PinnedDownload): Promise<PinnedDownloadResult> => chooser.via(r.url, url => base.download({ ...r, url })),
    downloadToFile: (r: PinnedFileDownload): Promise<PinnedFileResult> => chooser.via(r.url, url => base.downloadToFile({ ...r, url })),
  };
}
