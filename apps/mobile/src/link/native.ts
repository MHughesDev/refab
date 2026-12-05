// The remote link's native side as the app sees it (modules/refab-link, the
// Rust library apps/mobile/native/refab-link; remote-link.md, "The phone").
// Passed in through the Platform, so tests use a fake.
//
// The link keys and the link secret `S` are secrets (CLAUDE.md rule 5): they
// live only in secure storage (pairing/store.ts) and are handed to the
// native module when the link starts. Never logged, never in an error.

/** What `status()` and `awaitSettled()` answer. */
export type LinkStatus =
  | { state: 'stopped' }
  | { state: 'idle' }
  | { state: 'connecting' }
  | { state: 'connected'; path: 'ipv6' | 'ipv4' }
  | { state: 'unreachable' };

/** What `start()` needs, all 64 lower-case hex characters but the STUN list. */
export interface LinkStartConfig {
  pcLinkKey: string;
  phoneSeed: string;
  linkSecret: string;
  stunServers: string[];
}

/** The Expo module `RefabLink` (modules/refab-link/index.ts). */
export interface RemoteLinkNative {
  /** A new Ed25519 link key: its seed (secret) and public key, hex. */
  generateKey(): Promise<{ seed: string; publicKey: string }>;
  /** Starts the link (stopping any earlier one); the loopback port the pinned client connects to. Rejects when it cannot start. */
  start(config: LinkStartConfig): Promise<number>;
  /** Waits until the link is connected or unreachable, at most `timeoutMs`. */
  awaitSettled(timeoutMs: number): Promise<LinkStatus>;
  status(): LinkStatus;
  stop(): void;
  /** Fired by the module's network callback while the link runs: the phone's network changed. */
  addListener(event: 'onNetworkChanged', listener: () => void): { remove(): void };
}

/** The STUN servers the phone asks (the PC's defaults, remote-link.md). */
export const STUN_SERVERS = ['stun.cloudflare.com:3478', 'stun.l.google.com:19302'];

/** remote-link.md, "The phone": no path within 15 s. */
export const LINK_UNREACHABLE_MESSAGE =
  "Can't reach your PC from this network. Try Wi-Fi, or check that Reach from anywhere is on in Refab on your PC.";

/** The connection status while the app uses the link. */
export const REMOTE_LABEL = 'Remote';

export const HEX64 = /^[0-9a-f]{64}$/;

/** A status from the native module, checked; anything unexpected is `stopped`. */
export function linkStatusOf(value: unknown): LinkStatus {
  const v = value && typeof value === 'object' ? (value as { state?: unknown; path?: unknown }) : {};
  switch (v.state) {
    case 'idle':
    case 'connecting':
    case 'unreachable':
      return { state: v.state };
    case 'connected':
      return { state: 'connected', path: v.path === 'ipv6' ? 'ipv6' : 'ipv4' };
    default:
      return { state: 'stopped' };
  }
}
