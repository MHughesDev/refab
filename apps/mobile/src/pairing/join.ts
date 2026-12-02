// Joining the PC by its QR code (safety-policy.md "Pairing a phone"):
// read the payload, connect to the address in it accepting only the
// certificate whose fingerprint it names, claim the one-time code, and keep
// the device credential with the pinned fingerprint in secure storage. From
// then on the phone trusts no other certificate for this server.

import { claimPairing, RefabApiError } from '../api/client.ts';
import type { PairedServer } from '../api/client.ts';
import type { PinnedTransport } from '../api/transport.ts';
import { parsePairingQr } from './qr.ts';
import { isCredentialFor } from './store.ts';
import type { PairingStore } from './store.ts';

export class PairingRefused extends Error {
  readonly code: string;

  constructor(code: string, message: string) {
    super(message);
    this.name = 'PairingRefused';
    this.code = code;
  }
}

/** A phone name for the tray's list: trimmed, 1 to 64 characters, no control characters. */
export function cleanPhoneName(name: string): string {
  // eslint-disable-next-line no-control-regex
  const cleaned = name.replace(/[\u0000-\u001f\u007f]/g, '').trim().slice(0, 64);
  return cleaned.length > 0 ? cleaned : 'Android phone';
}

/**
 * Pairs with the PC whose QR code was scanned. Throws `QrError` for a bad
 * code, `CertificateMismatchError` when the server's certificate is not the
 * one in the code, `PcUnreachableError` when the PC does not answer, and
 * `PairingRefused` when the server refuses the code.
 */
export async function joinByQr(
  scanned: string,
  phoneName: string,
  deps: { transport: PinnedTransport; store: PairingStore },
): Promise<PairedServer> {
  const invite = parsePairingQr(scanned);
  let claimed;
  try {
    claimed = await claimPairing(
      deps.transport,
      { host: invite.host, port: invite.port, fingerprint: invite.fingerprint },
      { code: invite.code, name: cleanPhoneName(phoneName) },
    );
  } catch (e) {
    if (e instanceof RefabApiError) {
      if (e.status === 403) {
        throw new PairingRefused('invalid_code', 'This code was already used or has expired. Show a new code in the tray and scan it again.');
      }
      if (e.status === 429) {
        throw new PairingRefused('rate_limited', 'Too many tries. Wait a minute, then scan a new code.');
      }
      throw new PairingRefused(e.code, 'The PC refused to pair. Show a new code in the tray and scan it again.');
    }
    throw e;
  }
  if (!claimed || typeof claimed.phone_id !== 'string' || typeof claimed.credential !== 'string' || !isCredentialFor(claimed.credential, claimed.phone_id)) {
    throw new PairingRefused('bad_answer', 'The PC gave an answer this app does not understand. Update Refab on the PC and the phone.');
  }
  const paired: PairedServer = {
    host: invite.host,
    port: invite.port,
    fingerprint: invite.fingerprint,
    phoneId: claimed.phone_id,
    credential: claimed.credential,
  };
  await deps.store.save(paired);
  return paired;
}
