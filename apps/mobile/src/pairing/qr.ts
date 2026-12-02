// The pairing QR code the tray shows (safety-policy.md "Pairing a phone"):
//
//   refab://pair?v=1&a=<host:port>&c=<code>&f=<fingerprint>
//
// with the parameters in this order and nothing else. `a` is the server's
// local-network listener (IPv6 in brackets), `c` the one-time code (32
// lower-case hex characters), `f` the SHA-256 of the server's DER
// certificate (64 lower-case hex characters). The phone refuses a version it
// does not know, and an address that is not on a private local network: the
// server never listens anywhere else, so such a code is not from a Refab
// tray.

export interface PairingInvite {
  host: string;
  port: number;
  code: string;
  fingerprint: string;
}

export type QrProblem = 'not_refab' | 'unsupported_version' | 'malformed' | 'not_local_network';

export class QrError extends Error {
  readonly problem: QrProblem;

  constructor(problem: QrProblem, message: string) {
    super(message);
    this.name = 'QrError';
    this.problem = problem;
  }
}

const PREFIX = 'refab://pair?';
const PAYLOAD = /^refab:\/\/pair\?v=1&a=([^&]+)&c=([0-9a-f]{32})&f=([0-9a-f]{64})$/;

function parseIpv4(host: string): number[] | undefined {
  const parts = host.split('.');
  if (parts.length !== 4) return undefined;
  const out: number[] = [];
  for (const p of parts) {
    if (!/^(0|[1-9][0-9]{0,2})$/.test(p)) return undefined;
    const n = Number(p);
    if (n > 255) return undefined;
    out.push(n);
  }
  return out;
}

/** IPv4 10/8, 172.16/12, 192.168/16. */
function isPrivateIpv4([a, b]: number[]): boolean {
  return a === 10 || (a === 172 && b >= 16 && b <= 31) || (a === 192 && b === 168);
}

/** IPv6 fc00::/7 (unique local). */
function isPrivateIpv6(host: string): boolean {
  if (!/^[0-9a-fA-F:]+$/.test(host) || !host.includes(':') || (host.match(/::/g) ?? []).length > 1) return false;
  const first = host.split(':')[0];
  if (first.length === 0 || first.length > 4) return false;
  const value = parseInt(first, 16);
  return (value & 0xfe00) === 0xfc00;
}

function parseAddress(address: string): { host: string; port: number } {
  let host: string;
  let portText: string;
  const v6 = /^\[([^\]]+)\]:([0-9]{1,5})$/.exec(address);
  if (v6) {
    host = v6[1];
    portText = v6[2];
    if (!isPrivateIpv6(host)) {
      throw new QrError('not_local_network', 'This code points outside your local network. Scan the code in the Refab tray on your PC.');
    }
  } else {
    const v4 = /^([0-9.]+):([0-9]{1,5})$/.exec(address);
    if (!v4) throw new QrError('malformed', 'This Refab code is damaged. Show a new code in the tray and scan it again.');
    const parts = parseIpv4(v4[1]);
    if (!parts) throw new QrError('malformed', 'This Refab code is damaged. Show a new code in the tray and scan it again.');
    if (!isPrivateIpv4(parts)) {
      throw new QrError('not_local_network', 'This code points outside your local network. Scan the code in the Refab tray on your PC.');
    }
    host = v4[1];
    portText = v4[2];
  }
  const port = Number(portText);
  if (!Number.isInteger(port) || port < 1 || port > 65535) {
    throw new QrError('malformed', 'This Refab code is damaged. Show a new code in the tray and scan it again.');
  }
  return { host, port };
}

/** Reads a scanned QR payload, or throws a `QrError` that says what to do. */
export function parsePairingQr(raw: string): PairingInvite {
  const text = raw.trim();
  if (!text.startsWith(PREFIX)) {
    throw new QrError('not_refab', 'This is not a Refab pairing code. Open the Refab tray on your PC and choose "Pair a phone".');
  }
  const version = /^refab:\/\/pair\?v=([^&]*)(&|$)/.exec(text);
  if (!version || version[1] !== '1') {
    throw new QrError('unsupported_version', 'This pairing code is from a newer Refab. Update the app and scan it again.');
  }
  const m = PAYLOAD.exec(text);
  if (!m) throw new QrError('malformed', 'This Refab code is damaged. Show a new code in the tray and scan it again.');
  const { host, port } = parseAddress(m[1]);
  return { host, port, code: m[2], fingerprint: m[3] };
}

/** `https://host:port`, with an IPv6 host in brackets. */
export function baseUrlOf(host: string, port: number): string {
  return host.includes(':') ? `https://[${host}]:${port}` : `https://${host}:${port}`;
}
