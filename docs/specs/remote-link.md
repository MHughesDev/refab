# Remote link

A paired phone reaches the PC from any network (mobile data, another Wi-Fi) over a direct, encrypted tunnel, with no relay (ADR-0055). This spec is the contract for the server's `remote` module, the shared crate `packages/link` (package `refab-remote-link`: not `refab-link`, which is the bridge's cloud-link crate, ADR-0018), the phone's Expo module `refab-link` and the Windows app's switch.

## What it is and is not
- It is a second way to reach the **same** phone surface the local-network listener serves (`safety-policy.md`, "Two listeners"): `/healthz` and `/v1/…`, over the server's own HTTPS with the pinned certificate, with the phone's device credential on every request. Nothing else is served over it: never the hub, MCP, bridge files, agent uploads, and never pairing (`/v1/pairing/…` → `404`).
- It is never a way to pair, and never a way around credentials, approvals, the bridge's gate or the human-only rules.
- It is **off by default**. Only a person in the Windows app turns it on or off (`POST /v1/remote-link` `{enabled}`, tray only: a phone gets `403 tray_only`, an agent `403 human_only`). No tool, agent or the Assistant can change it.
- Only phones paired with a link key, whose **Remote access** a person turned on, can use it ("Security requirements"). Removing a phone (`DELETE /v1/phones/{id}`) ends its remote access at once: its QUIC connections close and the PC stops looking for its knocks.

## Keys and secrets
| Name | What | Made | Kept |
|---|---|---|---|
| PC link key | Ed25519 key pair | at the server's first start | private key with DPAPI (`secrets`) |
| Phone link key | Ed25519 key pair | by the phone, before it claims a pairing code | private key in the phone's secure storage |
| Link secret `S` | 32 random bytes, one per phone | by the server at the claim | PC: DPAPI; phone: secure storage |

Pairing (unchanged QR code, `safety-policy.md`, "Pairing a phone") gains two fields:
- `POST /v1/pairing/claim` `{code, name, link_key}`: `link_key` is the phone's Ed25519 public key, 64 lower-case hex characters. Optional for compatibility; a phone paired without it has no remote access.
- `201 {phone_id, credential, pc_link_key, link_secret}`: `pc_link_key` the PC's Ed25519 public key, `link_secret` `S`, both 64 lower-case hex. Only returned at the claim, never again. A `link_key` that is not 64 lower-case hex characters is `400 bad_request`; without `link_key` the response has neither field.
- Phones paired before the link have no link key (their stored record has none) and so no remote access until they pair again.

Neither the link key nor `S` is logged. `S` is never sent anywhere except in that claim response, over the pinned HTTPS on the local network.

## Derived keys
All with HKDF-SHA256, salt empty, IKM `S`, and the `info` string given (UTF-8, then any integer as 8 bytes big-endian):
- `K_rec = HKDF(S, "refab-link record key v1")`, 32 bytes: the AEAD key for DHT records (ChaCha20-Poly1305).
- `K_mac = HKDF(S, "refab-link knock mac v1")`, 32 bytes: the knock MAC key (HMAC-SHA256).
- `seed_pc(h) = HKDF(S, "refab-link pc record v1" ‖ h)`, 32 bytes: the Ed25519 seed of the DHT key the PC publishes under in hour `h = floor(unix_seconds / 3600)`.
- `seed_knock(m) = HKDF(S, "refab-link knock record v1" ‖ m)`, 32 bytes: the seed of the key the phone publishes its knock under in five-minute slot `m = floor(unix_seconds / 300)`.
- `tag(m) = HMAC(K_mac, "tag" ‖ m)[0..8]`: identifies the phone in a datagram knock without naming it.

## DHT records (Mainline DHT through pkarr, DHT only)
- pkarr with only its DHT backend: no HTTP pkarr relays, no other servers (`Client::builder().no_relays()`). Bootstrap with mainline's default bootstrap nodes; they only introduce DHT nodes.
- A record is a signed pkarr packet holding one TXT record `_refab` whose value is `base64url(nonce12 ‖ ChaCha20-Poly1305(K_rec, nonce12, body, aad = "refab-link" ‖ kind))`, `kind` the byte `P` (PC addresses) or `K` (a knock). base64url is unpadded (RFC 4648 §5); a TXT character-string holds at most 255 bytes, so the writer splits the value into strings of 255 characters and a reader joins them in order. The body is JSON, at most 600 bytes; a writer seals at most the first 8 addresses, so a body never exceeds it:
  - PC record (`P`): `{"v":1,"addrs":["203.0.113.5:47102","[2001:db8::5]:47102",…],"at":<unix seconds>}`; at most 8 addresses.
  - Knock (`K`): `{"v":1,"addrs":[…phone's public addresses…],"nonce":"<32 hex>","at":<unix seconds>}`.
- A reader rejects, before decoding, a value longer than 840 characters (the base64url of 12 + 600 + 16 bytes); then a record that does not decrypt, a body over 600 bytes, an unknown `v`, an `at` more than 2 hours (PC record) or 120 s (knock) away from its clock in either direction, more than 8 addresses, or any address that is not a global unicast address with a non-zero port (no private, loopback, link-local, shared 100.64/10, multicast, unspecified or reserved address; for IPv6 only 2000::/3, so no IPv4-mapped address).
- The PC publishes its record for each remote-enabled phone under `seed_pc(h)`: when the link is turned on, when its addresses change, every 30 minutes, and for hour `h+1` in the last 5 minutes of hour `h`. The phone looks up `h` and, if missing, `h-1`.
- The phone publishes a knock under `seed_knock(m)` when it wants to connect. While the link is on, the PC looks up each remote-enabled phone's knock under `m` and `m-1` every 5 s, at most 4 lookups in flight. A knock with a `nonce` already seen is ignored; the PC remembers a knock record's nonce for 240 s, as long as the record can be valid.

## The PC's addresses
- One UDP socket on port **47102** (setting `remote_link.port`), all interfaces (`[::]` dual-stack), owned by the `remote` module. QUIC and STUN share it; a packet whose first two bits are `00` and that carries the STUN magic cookie `0x2112A442` at bytes 4–7 is STUN, a packet starting with `RFK1` is a knock, anything else is QUIC.
- Public IPv4: STUN Binding requests (RFC 8489) to the servers in `remote_link.stun_servers` (default `stun.cloudflare.com:3478`, `stun.l.google.com:19302`), every 60 s (that rediscovery is also how a network change is noticed: the server does not watch the network). Two servers answering different ports means symmetric NAT; the status says so.
- IPv6: the PC's global unicast addresses (2000::/3, not temporary-deprecated), with the socket's port.
- Router mapping (setting `remote_link.port_mapping`, default on): UPnP-IGD, PCP and NAT-PMP through `portmapper`, for the UDP port only, leased for at most 2 hours (`portmapper` asks UPnP-IGD and NAT-PMP for 2 hours and PCP for 1 hour), renewed before it expires, removed when the link is turned off or Refab quits.
- The PC publishes only the addresses a phone accepts (global unicast with a non-zero port, as a reader checks them, "DHT records"), each once, at most 8. Any other address it learns, such as a router's 100.64/10 "external" address behind carrier NAT, a private one behind a second router, or a non-global address in a STUN answer, is left out: one such address would make the phone refuse the whole record.
- The Windows Firewall needs an inbound rule for `refab-api.exe`, UDP 47102, all profiles. The Windows app adds it with one administrator prompt when a person turns the link on (as ADR-0048's rule), and removes it when they turn it off.

## Stealth: the knock
Nothing answers on the UDP port unless a knock came first.
- **Datagram knock**, 44 bytes: `"RFK1"` (4) ‖ `tag(m)` (8) ‖ `at` (8, unix seconds, big-endian) ‖ `nonce` (16) ‖ `HMAC(K_mac, all previous bytes)[0..8]`.
- The PC checks, in this order, dropping silently on any failure: length and magic; a phone whose `tag(m)` or `tag(m-1)` matches, among remote-enabled phones; `|now − at| ≤ 60 s`; the MAC (constant time); `nonce` not seen in the last 120 s. On success it allows QUIC packets **from that source address and port** for 60 s; every packet from it after that renews the 60 s, so an open connection (with the phone's keep-alives) stays allowed and a quiet address closes on its own. At most 200 knocks whose tag names a remote-enabled phone are checked (clock, MAC) per second; more are dropped unread. A datagram whose tag names no phone is dropped without counting toward that, so junk cannot spend the budget and shut the phones out (the tag comparison is constant time and runs over every phone).
- A QUIC packet from an address not allowed is dropped unread. QUIC never sees it, so the port sends nothing to a scanner.
- The PC also sends datagram knocks (with its own direction: `"RFP1"` instead of `"RFK1"`, same layout) to the phone's addresses from a fresh knock record, every 250 ms for 15 s, so the phone's NAT opens toward the PC. A newer knock from the same phone ends the burst before it (one burst per phone at a time). The phone ignores datagrams from addresses it did not try.

## QUIC
- quinn, TLS 1.3 by rustls with **raw public keys** (RFC 7250) on both sides, ALPN `refab-link/1`. The phone is always the client, the PC always the server.
- The PC accepts a client key only if it is the link key of a paired, remote-enabled phone; the phone accepts only `pc_link_key`. No certificates, no names. Keys travel as Ed25519 SubjectPublicKeyInfo DER (RFC 7250 `RawPublicKey`), with no chain; only the `ed25519` signature scheme is offered or accepted.
- Handshakes: at most 10 new ones per second in all, each given 10 s; a source address whose handshakes fail 5 times in a minute is ignored (knocks included) for 10 minutes.
- Idle timeout 60 s; the phone sends keep-alives every 20 s while the app is in the foreground. Connection migration is on (the phone changing networks keeps the connection when possible). Packets from the phone's new address are dropped like any other until it knocks from there, so on a network change the phone first sends a datagram knock from its new socket, then lets QUIC migrate (path validation) to it.
- At most 2 connections per phone and 16 bidirectional streams per connection; more are refused.

## Streams
- Each bidirectional stream is one byte stream into the server's local-network listener stack, in process: the same TLS acceptor (with the TLS handshake limits of `safety-policy.md`), the same router with `Side::Lan`, marked as coming over the remote link from phone `phone_id`. Requests over the link carry no peer address (the app sees `0.0.0.0:0`), so the phone's address never reaches the app, its logs or the activity log.
- A request over the link whose device credential is not the same `phone_id` as the QUIC client key is refused `401`, like an unknown credential.
- Pairing endpoints are `404` over the link.
- The activity log records `remote_link.enabled` and `remote_link.disabled` (by the tray, or by the system with `reason: "kill_switch"`), `phone.remote_on` / `phone.remote_off` / `phone.remote_disconnected_by_tray` (by the tray) and `phone.remote_connected` (phone ID, path kind: `ipv6`, `mapped`, `punched`, `first`, `new_network`) / `phone.remote_disconnected`, never addresses.

## The phone
- The Expo module `refab-link` wraps a Rust library (`apps/mobile/native/refab-link`, crate `refab-link-mobile`, reached over plain JNI (ADR-0056), built with cargo-ndk for `arm64-v8a`, `armeabi-v7a`, `x86_64`). It exposes `start(config) → port` (Kotlin also gets the link token, below), `stop()`, `status()` and `networkChanged()`.
- `start` listens on `127.0.0.1:<random port>` (IPv4 loopback only, not `::1` or any other address); each TCP connection the app opens to it becomes one QUIC stream. The app's pinned HTTPS client (`refab-pinned-http`) connects there exactly as it would to the PC's local address: same pin, same credential.
- **Only Refab uses the port.** Other apps on the phone can connect to loopback too, so each `start` also makes a random 32-byte link token, kept only in memory and handed only to Kotlin (the JNI `start` returns the port and the token; it never reaches JS and is never logged). Every connection must send exactly that token as its first 32 bytes within 2 s; the library compares it in constant time, and a connection without it, with a wrong one, or too slow is closed with nothing forwarded and no QUIC stream opened. The pinned HTTPS client writes the token first, before TLS, on every connection it opens to the link's port (`LinkToken`, set when the link starts, cleared when it stops). At most 16 local connections are carried at once; more are closed on accept.
- **Which path:** the app tries the PC's local address first (as today, 1.5 s). If that fails and the phone has a link key, it uses the link.
- **Connecting:** STUN for the phone's own public addresses; look up the PC record; publish a knock; then, every 250 ms for up to 15 s, send datagram knocks to every PC address and try QUIC to each (IPv6 first). The first handshake that completes wins; the others are dropped.
- Kotlin tells the library about network changes (`ConnectivityManager.NetworkCallback` → `networkChanged()`), which binds a new UDP socket, sends datagram knocks from it to the PC's addresses, lets QUIC migrate the connection to it, and re-runs STUN.
- The phone ignores every datagram from an address it did not try: QUIC only from the PC addresses of the current attempt, STUN answers only from the servers it asked and only for a transaction it started; `RFP1` knocks are dropped after they did their work (opening the phone's NAT). The library runs only while the app is in the foreground.
- When no path works within 15 s: "Can't reach your PC from this network. Try Wi-Fi, or check that **Reach from anywhere** is on in Refab on your PC."

## The Windows app
- Settings → Phones & agents → **Reach from anywhere** (switch, off). Turning it on shows what it does ("Your paired phones can reach this PC from any network. Nothing else can.") and the administrator prompt for the firewall rule.
- Status line under the switch, from `GET /v1/remote-link` (tray only), the status object bare: `{enabled, running, port, port_mapping, addresses: [{kind: "ipv4"|"ipv6"|"mapped", addr}], nat: "open"|"cone"|"symmetric"|"unknown", phones_connected, connected_phones: [phone_id…]}`. `POST /v1/remote-link` `{enabled}` returns the same object after the change. The settings (`remote_link.port`, `remote_link.stun_servers`, `remote_link.port_mapping` and the switch) live in the server's own `remote_link` table, not in the settings layers: no settings route, phone, agent or bridge reads or writes them. Plain words: "Reachable directly (IPv6)", "Reachable through your router", "Phones connect by hole punching", "Your network may block phones on mobile data (strict NAT and no IPv6)".
- Each paired phone row (`GET /v1/phones`) carries `link_key` (paired with one), `remote` (remote access on now), `remote_lapsed` (turned on but lapsed after 30 days unseen) and `connected_remotely`, with a **Remote access** switch (`PATCH /v1/phones/{id}` `{remote}`; `409 no_link_key` for a phone without a link key) and, while connected, **Disconnect** (`POST /v1/phones/{id}/disconnect-remote` → `{closed}`; closes its connections now, its remote access stays as it is). Both tray only and human only.

## Security requirements
The link is the only part of Refab that faces the internet, so it carries these on top of everything above. Each is tested.
- **Per-phone opt-in.** Turning the link on gives no phone remote access by itself. A person turns on **Remote access** for each phone in the Windows app (`PATCH /v1/phones/{id}` `{remote: true}`, tray only, human only); new phones start with it off. A phone not seen for 30 days loses it (the person can turn it on again).
- **Lost phone.** Removing a phone in the Windows app or turning its remote access off cuts it off at once (connections closed, records no longer published, knocks ignored). The Windows app's **Stop everything** also turns the link off: `POST /v1/kill-switch` turns it off on the server too, whoever engaged it. When a phone engages it over the link itself, the setting is off and no new knock, key or handshake is accepted at once, and the open connections close 1 s later, so that phone gets the answer instead of a broken connection.
- **Nothing before authentication.** Before a knock's MAC checks, the PC allocates nothing per sender, keeps no state, sends nothing and logs nothing. The knock parser does fixed-size reads only; it and the record parser are fuzzed (`cargo fuzz` targets, run in CI for a short time).
- **No amplification.** The PC sends `RFP1` knocks only to addresses from a record that decrypted with that phone's `S`, at most 8 addresses, 4 per second each, for 15 s per knock, and at most one burst per phone at a time.
- **Limits.** At most 200 knocks whose tag names a phone checked per second in all (junk does not count); at most 10 QUIC handshakes per second; a source address that fails a QUIC handshake 5 times in a minute is ignored for 10 minutes.
- **Forward secrecy and pinning.** QUIC uses TLS 1.3 only (ephemeral key exchange), the PC accepts only the stored phone keys and the phone only `pc_link_key`; the inner HTTPS keeps its own pin. No fallback to any other path that skips either check.
- **Short router mapping.** Router mappings are requested for 2 hours and renewed, so a crash leaves a mapping that still answers nothing and lapses on its own.
- **Telling the person.** The first time a phone connects from outside the local network, and each time it connects from a new network, the Windows app shows a notification ("Pixel 8 connected from outside your network"; the supervision channel's `notification` with `kind: "remote_connected"`, always sent) and the activity log records it. A network is identified by `HMAC-SHA256(S, "refab-link network v1" ‖ prefix)[0..8]` in hex, the prefix being the source address's /24 (IPv4) or /48 (IPv6); the PC keeps the last 16 such hashes per phone, with DPAPI, and never the address. The Windows app shows every phone connected remotely now, with a **Disconnect** button.
- **Away from the printer.** Over the link, the phone's bed-clear confirmation says "You're not at home. Confirm only if you know the bed is clear, for example from the camera." Approvals and the bridge's gate are otherwise unchanged; Auto-approve still needs the tray's per-printer opt-in on the PC.
- **Secrets.** `S`, link private keys and credentials are never logged, never in error messages, zeroized after use in memory where the library allows, held with DPAPI on the PC and in the Android Keystore-backed secure storage on the phone.
- **Review.** Before release, the link gets an independent security review (work package R-04): the code, the threat model in this section, and a scan of the port from the internet with the link on, which must show no response.

## Tests (each rule gets one)
- `refab-remote-link`: derivations against fixed vectors; record seal/open; reject wrong key, old `at`, too many or non-global addresses, unknown `v`; knock MAC, clock window, replay, wrong tag.
- Server: the knock gate (QUIC dropped before a knock, allowed for 60 s after, only from that address; replay dropped; rate limits; nothing kept before the MAC; handshake limits and the 10-minute ignore); a key not paired is refused; a removed phone, or one whose remote access is turned off, is cut off at once; Disconnect; credential/phone mismatch → `401`; pairing `404` over the link; hub and MCP `404`; the switches are tray only and human only; off and the kill switch close connections; remote access off by default and lapsing; TLS 1.2 refused; the knock-back limits; a connection moving to a new address after a knock; the `remote_connected` notification.
- End to end in CI: two endpoints on loopback through a simulated NAT (address- and port-dependent filtering) with an in-process DHT stand-in, connect by knock and hole punch, then `GET /v1/printers` with a phone credential.
- Interop in CI (`tests/e2e`, `remote_link.rs`): the phone's own library (`refab-link-mobile`) against the real server on loopback with a shared in-memory DHT: pairing with a link key, the tray's two switches, the library's lookup, knock and QUIC, then the pinned HTTPS through its local port (token first) to `GET /v1/printers`.
