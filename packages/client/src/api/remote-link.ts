// The remote link as the server's API shows it (ADR-0055;
// remote-link.md, "The Windows app" and "Security requirements"):
// `GET /v1/remote-link` and `POST /v1/remote-link {enabled}`, both tray
// only (a phone gets `403 tray_only`, an agent `403 human_only`). Only the
// Windows app's own **Reach from anywhere** switch sends the POST, from a
// person's click; no tool, agent or Assistant card can.

/** One public address the PC found for the link. */
export interface RemoteLinkAddress {
  /** `ipv4` (STUN), `ipv6` (a global address of the PC) or `mapped` (a port the router mapped). */
  kind: 'ipv4' | 'ipv6' | 'mapped';
  /** `203.0.113.5:47102`, `[2001:db8::5]:47102`. */
  addr: string;
}

/** What kind of NAT the PC is behind, from STUN. */
export type RemoteLinkNat = 'open' | 'cone' | 'symmetric' | 'unknown';

/** `GET /v1/remote-link` (and the answer to the POST). */
export interface RemoteLinkStatus {
  enabled: boolean;
  /** `remote_link.port`, 47102 by default. */
  port: number;
  addresses: RemoteLinkAddress[];
  nat: RemoteLinkNat;
  phones_connected: number;
}

/** `POST /v1/remote-link`. */
export interface RemoteLinkChange {
  enabled: boolean;
}

/**
 * The link's fields of a paired phone in `GET /v1/phones` (assumed from
 * remote-link.md until the server's routes land; absent means `false`).
 */
export interface PhoneLinkFields {
  /** Paired with a link key: it can be given remote access at all. */
  link_key?: boolean;
  /** A person turned its **Remote access** on (`PATCH /v1/phones/{id}` `{remote}`, tray only). */
  remote?: boolean;
  /** Its remote access was turned off because it was not seen for 30 days. */
  remote_lapsed?: boolean;
  /** Connected over the remote link now. */
  connected_remotely?: boolean;
}

/** The answer's status object, whether bare or as `{remote_link: …}`. */
export function remoteLinkOf(body: unknown): RemoteLinkStatus {
  if (body && typeof body === 'object' && 'remote_link' in body) {
    return (body as { remote_link: RemoteLinkStatus }).remote_link;
  }
  return body as RemoteLinkStatus;
}

export const REMOTE_LINK_WORDS = {
  off: 'Off. Phones reach this PC only on your local network.',
  ipv6: 'Reachable directly (IPv6)',
  mapped: 'Reachable through your router',
  punched: 'Phones connect by hole punching',
  blocked: 'Your network may block phones on mobile data (strict NAT and no IPv6)',
  finding: 'Finding this PC’s public address…',
} as const;

/**
 * The status line under **Reach from anywhere**, in the spec's plain words:
 * IPv6 first, then a router mapping, then hole punching, and a warning for
 * a strict NAT with neither.
 */
export function remoteLinkWords(status: RemoteLinkStatus): string {
  if (!status.enabled) return REMOTE_LINK_WORDS.off;
  const kinds = new Set(status.addresses.map(a => a.kind));
  if (kinds.has('ipv6')) return REMOTE_LINK_WORDS.ipv6;
  if (kinds.has('mapped')) return REMOTE_LINK_WORDS.mapped;
  if (status.nat === 'symmetric') return REMOTE_LINK_WORDS.blocked;
  if (kinds.has('ipv4')) return REMOTE_LINK_WORDS.punched;
  return status.nat === 'unknown' ? REMOTE_LINK_WORDS.finding : REMOTE_LINK_WORDS.blocked;
}

/** `2 phones connected remotely now`, or nothing when none is. */
export function remotePhonesWords(count: number): string | undefined {
  if (count <= 0) return undefined;
  return count === 1 ? '1 phone connected remotely now' : `${count} phones connected remotely now`;
}
