// Joining the PC by its QR code (safety-policy.md "Pairing a phone"):
// read the payload, connect to the address in it accepting only the
// certificate whose fingerprint it names, claim the one-time code, and keep
// the device credential with the pinned fingerprint in secure storage. From
// then on the phone trusts no other certificate for this server.

import { claimPairing, PcUnreachableError, RefabApiError } from '../api/client.ts';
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

/**
 * What the pairing screen says when the PC does not answer (ADR-0045): the
 * phone is not on the PC's network, or Windows Firewall on the PC does not
 * let phones in yet (a declined administrator prompt, or a network Windows
 * calls Public).
 */
export const PAIRING_UNREACHABLE_MESSAGE =
  "Can't reach your PC. Your phone must be on the same network (the same Wi-Fi) as the PC. If it is, Windows Firewall on the PC may be keeping phones out: on the PC, open Refab, go to Home, This PC, and if it says phones can't connect, press Fix and allow the prompt. Windows must also call this network Private, not Public.";

/** The PC did not answer while pairing: a `PcUnreachableError` with the pairing screen's words. */
export class PairingUnreachable extends PcUnreachableError {
  constructor(kind: PcUnreachableError['kind']) {
    super(kind);
    this.message = PAIRING_UNREACHABLE_MESSAGE;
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
    if (e instanceof PcUnreachableError) throw new PairingUnreachable(e.kind);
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
