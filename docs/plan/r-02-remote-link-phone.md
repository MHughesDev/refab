# R-02 · The remote link on the phone

**Milestone:** R · **Status:** planned · **Depends on:** ADR-0055, `docs/specs/remote-link.md`, R-01's `packages/link` (`refab-remote-link`) API

## Goal
The phone side of the remote link, exactly as `docs/specs/remote-link.md` ("The phone", "QUIC", "Stealth", "DHT records") says. Read CLAUDE.md, ADR-0055, ADR-0051 (no Google services), `remote-link.md`, `apps/mobile/modules/refab-pinned-http`, `apps/mobile/src/pairing/`, `apps/mobile/src/api/` first.

`refab-remote-link` (lib `refab_remote_link`, workspace dep `refab-remote-link = { path = "packages/link" }`; the name `refab-link` is taken by the bridge) is written by R-01 with this API (do not write your own copy; merge commit 947006f from branch `r-01-remote-link` to get it; if it is not on your branch yet, merge the orchestrator's branch `claude/nice-newton-38iv0y` when it lands, and until then code against this API):
`LinkSecret([u8;32])`, `LinkSecret::derive() -> Derived`, `pc_record_seed(&LinkSecret, hour)`, `knock_record_seed(&LinkSecret, slot)`, `tag(&Derived, slot) -> [u8;8]`, `hour(unix)`, `slot(unix)`, `PcRecord { addrs: Vec<SocketAddr>, at }`, `KnockRecord { addrs, nonce: [u8;16], at }`, `seal_pc/open_pc(&Derived, …, now)`, `seal_knock/open_knock`, `is_global(IpAddr)`, `Direction { PhoneToPc, PcToPhone }`, `encode_knock(&Derived, Direction, slot, at, nonce16) -> [u8;44]`, `knock_tag(&[u8])`, `verify_knock(&Derived, Direction, &[u8], now)`, `classify(&[u8]) -> PacketKind { Stun, Knock, Quic }`.

1. **Rust library `apps/mobile/native/refab-link`** (a workspace member; crate `refab-link-mobile`, `cdylib` + `lib`), uniffi bindings for Kotlin:
   - `start(config: LinkConfig) -> u16`: config = PC link public key, the phone's link private key, `S`, STUN servers. Listens on `127.0.0.1:0`; each accepted TCP connection → one QUIC bi stream to the PC; returns the port.
   - Connecting per the spec: STUN (own public addresses); pkarr DHT only (`no_relays()`) lookup of the PC record (hour h, then h−1); publish a knock record; every 250 ms for up to 15 s send `RFK1` datagram knocks to every PC address and attempt QUIC (IPv6 first); first handshake wins. quinn client, rustls raw public keys (or the same fallback R-01 uses: self-signed cert whose key is the link key, verified only by key; follow R-01's choice), ALPN `refab-link/1`, keep-alive 20 s, migration on. Ignore datagrams from addresses not tried.
   - `stop()`, `status() -> LinkStatus { state: Idle|Connecting|Connected{path}|Unreachable, … }`, `network_changed()` (re-run STUN, rebind/migrate).
   - Same packet classification as the PC on the one UDP socket (STUN vs QUIC vs knock).
   - rustls with `ring` (not aws-lc-rs). Builds with cargo-ndk for `arm64-v8a`, `armeabi-v7a`, `x86_64`.
   - Tests on the host: connect to an in-process fake PC (quinn server + knock gate + in-memory rendezvous trait), stream bytes through the local port.
2. **Expo module `apps/mobile/modules/refab-link`** (Kotlin): loads the `.so`, wraps the uniffi API (`start`, `stop`, `status`, `networkChanged`), registers a `ConnectivityManager.NetworkCallback` while started, stops when the app goes to the background. Gradle builds the Rust library with cargo-ndk (a task the app's build runs; the CI `android-apk` job installs the Rust Android targets and `cargo-ndk`, pinned). Generated uniffi Kotlin is built, not committed, unless that is simpler (say which).
3. **Pairing:** before claiming, generate the phone link key (Ed25519, in Rust through the module, or Kotlin; the private key kept in the app's secure storage next to the credential); send `link_key` in `POST /v1/pairing/claim`; keep `pc_link_key` and `link_secret` from the answer in secure storage. Update `src/pairing/join.ts`, `store.ts` and their tests.
4. **Path choice** in the API client (`src/api/`): try the PC's local address first (1.5 s); if unreachable and the phone has link keys, start the link and send the same pinned HTTPS requests to `127.0.0.1:<port>` (the pin and credential unchanged; the TLS host check is by pin only, as today). Reconnect logic on network change. Show "Remote" in the connection status when on the link, and the spec's message when unreachable.
5. Licences: every new Rust crate permissive (`cargo deny`), every new Gradle dependency through `just licenses-android` and `apps/mobile/src/notices/maven.json` (`just android-notices`); no Google services (ADR-0051).
6. Docs: `docs/specs/app-ui.md` (connection status, the unreachable message), `docs/privacy.md` already covers STUN/DHT (check), `docs/store/data-safety.md` (the phone now contacts STUN servers and DHT nodes when away from home).

## Owns
- apps/mobile/** , apps/mobile/native/refab-link/** (new), Cargo.toml (add the member only), Cargo.lock
- .github/workflows/ci.yml and release.yml: the Android job's Rust/NDK steps only
- .github/license-allowlists/** only if a new module needs mapping
- docs/specs/app-ui.md, docs/store/**, docs/privacy.md

## Must not touch
- services/**, packages/link (R-01 owns it; report API problems instead), apps/bridge/** (R-03)
- Pairing security (QR, pin, one-time code) beyond adding the link fields

## Done when (proof)
- [ ] `cargo test -p refab-link-mobile` (host) passes, including the connect-through-the-local-port test
- [ ] `pnpm -C apps/mobile test` and typecheck pass
- [ ] The CI `android-apk` job builds the `.so` for the three ABIs and passes `just licenses-android` (CI is the proof; there is no Android SDK here)
- [ ] `just check` passes
