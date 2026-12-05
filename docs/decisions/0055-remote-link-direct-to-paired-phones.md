# The remote link: paired phones reach the PC from any network, directly, with no relay

## Status
Accepted (2026-12-04), by the owner's decision: "we need the mobile app and the windows app to be able to communicate on any network", with "a VPN type like thing baked into the system", "without using a relay server". Amends ADR-0028 ("Network": "The phone works on the same network as the PC; anything further is the user's own VPN"; "never UPnP, never a router port") and CLAUDE.md safety rule 4, which the owner changed in the same commit. Everything else in ADR-0028 stands.

## Context and Problem Statement
Under ADR-0028 a phone reaches the PC only on the same local network. The owner wants the paired phone to work from mobile data or any other Wi-Fi, with a tunnel built into Refab (no Tailscale or other VPN app), and with no relay server: not one of ours (ADR-0036: no servers), not a third party's. Safety rule 4 kept the PC unreachable from the internet. How can a phone reach the PC from anywhere while the PC stays invisible to everyone else and every physical action still passes the same checks?

Two devices behind home routers and mobile carriers' NAT can talk directly if each learns its public address, they swap addresses, and both send at once (UDP hole punching), or if one side is reachable (IPv6, or a port mapped on the home router). Swapping addresses needs a meeting place but not a relay: the BitTorrent Mainline DHT (millions of nodes, no owner) holds small signed records. Public STUN servers echo a device's public address and carry nothing else. Measured hole-punching success is about 70 % of attempts (Trautwein et al., IMC 2026, 4.4 M attempts); with IPv6 or a mapped port on the PC side it is higher. Without a relay, a connection is impossible when both sides are behind NAT that changes the outside port per destination (common on mobile carriers' CGNAT), there is no IPv6 path, and the home router refuses port mapping; or when the network blocks outbound UDP.

## Decision Drivers
- Safety rules 1–3, 6 unchanged: the tunnel adds a way to reach the server, never a way around pairing, credentials, approvals or the bridge's gate.
- The PC must stay invisible to anyone not paired: nothing answers a packet that is not from a paired phone.
- No relay and no server of ours; no third party sees anything but public addresses.
- Off by default; only a person at the PC turns it on.
- Permissive licences only; Rust on the PC (ADR-0014).

## Considered Options
1. **iroh with relays disabled.** Rejected after reading iroh 1.6.0: without relays it cannot learn its public address (its probes go only to relays) and its hole punching starts only on an existing connection.
2. **Our own small stack: QUIC (quinn) on one UDP socket, STUN, Mainline DHT records (pkarr, DHT only), router port mapping (portmapper), a stealth knock, and the existing HTTPS inside.**
3. **WireGuard (boringtun) on the PC and phone.** A full IP tunnel needs a virtual network interface on both sides (Android VpnService takes over the phone's VPN slot; Windows needs a driver), and still needs the same address discovery and hole punching. More moving parts for no gain: Refab needs one byte stream to one server, not an IP network.
4. **A relay of ours or a third party's.** Rejected by the owner.

## Decision Outcome
Chosen: option 2, **the remote link**. Its contract is `docs/specs/remote-link.md`.
- **Off by default.** A person turns it on in the Windows app (Settings → Phones & agents → **Reach from anywhere**). It is human-only and tray-only: no phone, agent or tool can turn it on or off (rule 6). Turning it off closes every remote connection, removes the router mapping and stops publishing at once.
- **Only paired phones, and only those a person allowed.** A phone gets remote access at pairing, which still happens only on the local network by scanning the QR code in person (ADR-0028). The pairing gives the phone the PC's link key and a per-phone link secret; the phone registers its own link key. Removing a phone ends its remote access at once.
- **Stealth.** The PC's UDP port answers nothing until it receives a valid knock: a datagram authenticated with that phone's link secret, fresh (60 s) and never seen before. Only then does the PC accept QUIC packets from that address, for 60 s, to start a handshake. A scan of the port sees nothing.
- **Two layers of authentication, then the same server.** QUIC (TLS 1.3, raw Ed25519 keys, RFC 7250) authenticates both ends by the keys swapped at pairing. Each QUIC stream then carries exactly what the local-network listener carries: the server's own HTTPS with the pinned certificate, and the phone's device credential on every request. The tunnel serves the local-network listener's surface and nothing else: `/healthz` and `/v1/…` for phones, never the hub, MCP, bridge files or agent uploads. Pairing (`/v1/pairing/…`) is refused over the link.
- **Finding each other without a relay.** The PC learns its public addresses (STUN to public servers, its global IPv6 addresses, a router port mapping by UPnP-IGD, NAT-PMP or PCP) and publishes them for each phone in the Mainline DHT, encrypted with that phone's link secret under a key that changes every hour, so observers can neither read them nor link records over time. A phone that wants to connect publishes a knock record the same way; the PC looks for knocks while the link is on, then both send at once.
- **What it cannot do** is said in the app: when no direct path exists, the phone says "Can't reach your PC from this network" and suggests Wi-Fi or the PC's own network.

### Consequences
- Good: the phone works on mobile data and other networks in most cases (estimated 85–95 % of home-plus-phone combinations when the router allows mapping or both sides have IPv6; about 70 % otherwise; to be measured on real networks).
- Good: no server of ours and no relay; ADR-0036 still holds.
- Good: the server's HTTP surface for phones is unchanged; one place to check credentials.
- Bad: the PC now sends and receives UDP on the internet while the link is on, and may open a router port. Mitigated by stealth (nothing answers without a valid knock), raw-key QUIC, and the HTTPS + credential inside. Rule 4 is amended accordingly.
- Bad: public STUN servers and DHT nodes see the PC's and phone's public IP addresses (not what they carry, not who they belong to). `docs/privacy.md` says so.
- Bad: connecting takes a few seconds (DHT lookups), up to about 15 s for a real hole punch.
- Bad: new code to keep secure: the knock, the record format and the hole punching. Unit tests for every rule, and a simulated-NAT test.
- Neutral: adds crate `packages/link` (`refab-link`: record and knock formats, key derivation; pure, shared by the server and the phone's native library), the server module `remote`, and the phone's Expo module `refab-link` (Rust through uniffi, built with cargo-ndk). Amends ADR-0018's table with that crate.

## More Information
- `docs/specs/remote-link.md` (the contract), `docs/specs/safety-policy.md` ("Two listeners", now with the remote link), `docs/privacy.md`, CLAUDE.md rule 4.
- Research: quinn 0.11 (MIT/Apache-2.0), pkarr 9 with only `dht` and `no_relays()` (MIT), mainline 8 (MIT), portmapper 0.20 (MIT/Apache-2.0), rustls raw public keys. Tailscale, "How NAT traversal works"; Trautwein et al., "Large-scale measurement of NAT traversal", arXiv 2510.27500.
