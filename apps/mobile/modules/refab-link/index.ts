// JS side of the RefabLink Expo module (android/…/RefabLinkModule.kt): the
// remote link (remote-link.md, "The phone"; ADR-0055, ADR-0056). The native
// side loads librefab_link_mobile.so (apps/mobile/native/refab-link, built by
// cargo-ndk) and calls it over JNI.
//
// `start` hands the link its keys and `S` (hex, from secure storage) and
// answers the loopback port the pinned HTTPS client (refab-pinned-http) then
// connects to. The link's per-start token, which every connection to that
// port sends first, goes from Kotlin straight to the pinned HTTPS module and
// never reaches JS. While started, the module watches the phone's network and
// fires `onNetworkChanged`; it stops the link when the app goes to the
// background. Nothing here logs; errors carry a code only.
//
// Needs a development build (`expo prebuild` / `expo run:android`).

import { NativeModule, requireNativeModule } from 'expo';

type Events = {
  onNetworkChanged: () => void;
};

declare class RefabLinkNative extends NativeModule<Events> {
  /** A new link key: `{seed, publicKey}`, 64 hex each. The seed goes only to secure storage. */
  generateKey(): Promise<{ seed: string; publicKey: string }>;
  /** Rejects with `ERR_LINK_START` when the link cannot start. */
  start(pcLinkKey: string, phoneSeed: string, linkSecret: string, stunServers: string[]): Promise<number>;
  /** Waits (off the JS thread) until the link is connected or unreachable: the status as JSON. */
  awaitSettled(timeoutMs: number): Promise<string>;
  /** The status as JSON: `{"state": "stopped" | "idle" | "connecting" | "connected" | "unreachable", "path"?: "ipv6" | "ipv4"}`. */
  status(): string;
  stop(): void;
  networkChanged(): void;
}

export default requireNativeModule<RefabLinkNative>('RefabLink');
