// Where pairing lives on the phone: the device's secure storage
// (expo-secure-store: the Android Keystore). The credential, the phone's
// link key and the link secret `S` (remote-link.md) are secrets (CLAUDE.md
// rule 5): kept only here and in memory, never logged, never in the chat or
// the A2UI data model.

import { FINGERPRINT_PATTERN } from '../api/transport.ts';
import type { PairedServer } from '../api/client.ts';
import { HEX64 } from '../link/native.ts';
import type { PairedLink } from '../link/path.ts';

/** The subset of expo-secure-store the app uses. */
export interface SecureStorage {
  getItemAsync(key: string): Promise<string | null>;
  setItemAsync(key: string, value: string): Promise<void>;
  deleteItemAsync(key: string): Promise<void>;
}

const KEY = 'refab.pairing.v1';

const CREDENTIAL = /^rfp\.([A-Za-z0-9_]{1,64})\.[0-9a-f]{64}$/;

/** True when `credential` is a device credential for `phoneId` (`rfp.<phone_id>.<64 hex>`). */
export function isCredentialFor(credential: string, phoneId: string): boolean {
  const m = CREDENTIAL.exec(credential);
  return !!m && m[1] === phoneId;
}

/** True when `link` holds the three keys, each 64 lower-case hex characters. */
export function isPairedLink(link: unknown): link is PairedLink {
  if (!link || typeof link !== 'object') return false;
  const l = link as Partial<PairedLink>;
  return [l.phoneSeed, l.pcLinkKey, l.linkSecret].every(v => typeof v === 'string' && HEX64.test(v));
}

function valid(p: Partial<PairedServer> | null | undefined): p is PairedServer {
  return (
    !!p &&
    typeof p.host === 'string' &&
    p.host.length > 0 &&
    typeof p.port === 'number' &&
    Number.isInteger(p.port) &&
    p.port > 0 &&
    p.port < 65536 &&
    typeof p.fingerprint === 'string' &&
    FINGERPRINT_PATTERN.test(p.fingerprint) &&
    typeof p.phoneId === 'string' &&
    typeof p.credential === 'string' &&
    isCredentialFor(p.credential, p.phoneId) &&
    (p.link === undefined || isPairedLink(p.link)) &&
    (p.awayFromHome === undefined || typeof p.awayFromHome === 'boolean')
  );
}

export class PairingStore {
  private readonly storage: SecureStorage;

  constructor(storage: SecureStorage) {
    this.storage = storage;
  }

  /** The paired server, or `undefined` when this phone is not paired. */
  async load(): Promise<PairedServer | undefined> {
    let text: string | null;
    try {
      text = await this.storage.getItemAsync(KEY);
    } catch {
      return undefined;
    }
    if (!text) return undefined;
    try {
      const parsed = JSON.parse(text) as Partial<PairedServer>;
      // A damaged link record costs only remote access, never the pairing.
      if (parsed && parsed.link !== undefined && !isPairedLink(parsed.link)) delete parsed.link;
      if (parsed && parsed.awayFromHome !== undefined && typeof parsed.awayFromHome !== 'boolean') delete parsed.awayFromHome;
      return valid(parsed) ? parsed : undefined;
    } catch {
      return undefined;
    }
  }

  async save(paired: PairedServer): Promise<void> {
    if (!valid(paired)) throw new Error('Refusing to store an incomplete pairing.');
    await this.storage.setItemAsync(KEY, JSON.stringify(paired));
  }

  /** Forgets the PC (the phone was removed in the tray, or the person chose to). */
  async forget(): Promise<void> {
    await this.storage.deleteItemAsync(KEY);
  }
}
