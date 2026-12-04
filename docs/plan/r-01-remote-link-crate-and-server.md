# R-01 · The remote link: `packages/link` and the server's `remote` module

**Milestone:** R · **Status:** planned · **Depends on:** ADR-0055, `docs/specs/remote-link.md`

## Goal
Build the PC side of the remote link exactly as `docs/specs/remote-link.md` says. Read CLAUDE.md, ADR-0055, `remote-link.md`, `safety-policy.md` ("Two listeners", "Pairing a phone"), and `services/api/src/listen/` and `services/api/src/pairing/` first.

1. **New crate `packages/link` (`refab-link`)**, pure (no I/O, no clock reads: time is passed in), added to the workspace and to ADR-0018's table through ADR-0055 (do not edit ADR-0018). Public API, used unchanged by R-02's phone library:
   - `pub struct LinkSecret([u8; 32])` (zeroized on drop, no `Debug` showing bytes), `pub struct Derived { k_rec, k_mac }` with `LinkSecret::derive() -> Derived`.
   - `pub fn pc_record_seed(s: &LinkSecret, hour: u64) -> [u8; 32]`, `pub fn knock_record_seed(s: &LinkSecret, slot: u64) -> [u8; 32]`, `pub fn tag(d: &Derived, slot: u64) -> [u8; 8]`; `pub fn hour(unix: u64) -> u64`, `pub fn slot(unix: u64) -> u64`.
   - `pub enum RecordKind { Pc, Knock }`, `pub struct PcRecord { addrs: Vec<SocketAddr>, at: u64 }`, `pub struct KnockRecord { addrs, nonce: [u8;16], at }`; `seal_pc(&Derived, &PcRecord, nonce12) -> String` / `open_pc(&Derived, &str, now) -> Result<PcRecord, RecordError>`, same for knocks (the TXT value, base64url, per the spec; JSON body ≤ 600 bytes; all reject rules of the spec).
   - `pub fn is_global(addr: IpAddr) -> bool`.
   - Datagram knocks: `pub enum Direction { PhoneToPc /* RFK1 */, PcToPhone /* RFP1 */ }`, `encode_knock(&Derived, Direction, slot, at, nonce16) -> [u8; 44]`, `pub fn knock_tag(datagram) -> Option<(Direction, [u8;8])>`, `verify_knock(&Derived, Direction, datagram, now) -> Result<[u8;16] /*nonce*/, KnockError>` (length, magic, tag for slot or slot-1, |now−at| ≤ 60, MAC constant-time). Replay tracking is the caller's (a small `ReplayWindow` type here, 120 s, bounded size).
   - `pub fn classify(packet: &[u8]) -> PacketKind { Stun, Knock, Quic }`.
   - Deps: hkdf, sha2, hmac, chacha20poly1305, base64, serde/serde_json, subtle, zeroize, rand_core (all permissive; check `cargo deny`). Fixed test vectors for every derivation, and a test for every reject rule.
2. **Server module `services/api/src/remote/`** (the binary owns the I/O):
   - The PC link key (Ed25519) made at first start and kept with DPAPI in `secrets` like the TLS key.
   - Pairing: `POST /v1/pairing/claim` takes optional `link_key`, returns `pc_link_key` and `link_secret`; store the phone's link key and `S` (DPAPI) with the phone. Migration for existing DBs. `docs/specs/safety-policy.md` "Pairing a phone" updated in the same change.
   - `GET /v1/remote-link` and `POST /v1/remote-link {enabled}` (tray only; phone `403 tray_only`, agent `403 human_only`; never a tool). Setting persisted (`remote_link.enabled`, `.port` 47102, `.stun_servers`, `.port_mapping`) in the install config as human-only settings (configuration spec updated).
   - One UDP socket (`[::]:port`, dual stack) with a custom quinn `AsyncUdpSocket` that classifies packets: STUN replies to the STUN client; knocks to the knock gate; QUIC only from addresses the gate allowed in the last 60 s, everything else dropped unread. Knock rate limit 200/s.
   - quinn server, rustls with raw public keys (RFC 7250, rustls ≥ 0.23 `RawPublicKey` support; if rustls can't do it, a custom `ClientCertVerifier`/`ServerCertVerifier` over a self-signed cert whose SubjectPublicKeyInfo is the link key, accepting only by key, and say so), ALPN `refab-link/1`, idle 60 s, ≤ 2 connections per phone, ≤ 16 streams each. Accept only keys of paired, remote-enabled phones.
   - Each accepted bi stream → the local-network listener's stack in process (its TLS acceptor and limits, its router, `Side::Lan`), with an extension marking `Remote { phone_id }`. Refactor `listen` so both the TCP LAN listener and the link feed one function that takes an `AsyncRead + AsyncWrite` stream. The LAN listener need not be on for the link to work. Over the link: pairing `404`; a credential for another phone `401`.
   - STUN client (RFC 8489 Binding, ~50 lines or `stun-rs`), every 60 s and on change; NAT kind from two servers. Global IPv6 addresses. Router mapping with `portmapper` (UPnP, PCP, NAT-PMP) when `port_mapping` is on; removed on off/quit.
   - DHT with `pkarr` (DHT only, `no_relays()`): publish each remote-enabled phone's PC record (on, on change, every 30 min, next hour in the last 5 min); poll each phone's knock (slots m, m−1) every 5 s, ≤ 4 lookups in flight. On a fresh knock: send `RFP1` knocks to its addresses every 250 ms for 15 s.
   - Abstract the DHT behind a trait (`Rendezvous`) so tests use an in-memory one.
   - Removing a phone closes its connections and drops it from publishing/polling at once. Turning off closes everything, stops publishing and removes the mapping.
   - Activity log events of the spec; never log addresses, keys or `S`.
3. **Tests:** every rule in the spec's Tests section on the server side, plus an end-to-end test in `services/api` (or `tests/e2e`) with a client built from `refab-link` + quinn on loopback through a simulated NAT (a UDP forwarder with address- and port-dependent filtering) and the in-memory rendezvous: knock, hole punch, then an HTTPS `GET /v1/printers` with a phone credential over a stream.
4. Licences: check every new crate (and transitive ones) with `cargo deny`; nothing outside policy.

## Owns
- packages/link/** (new), Cargo.toml (workspace members/deps), Cargo.lock, deny.toml if needed
- services/api/** (remote module, listen refactor, pairing, config, migrations, tests)
- docs/specs/remote-link.md (only to fix contradictions you find; say which), docs/specs/safety-policy.md (pairing fields), docs/specs/configuration.md (settings), docs/specs/desktop-app.md only if it lists tray-only routes

## Must not touch
- apps/** (R-02, R-03 are in flight), accepted ADRs, CLAUDE.md
- Any safety check other than adding the link's own; the LAN listener's existing rules stay as they are

## Done when (proof)
- [ ] `cargo test -p refab-link` and `cargo test -p refab-api` pass (name the new tests), clippy clean, `cargo deny check` passes
- [ ] The end-to-end link test passes
- [ ] `just check` passes
