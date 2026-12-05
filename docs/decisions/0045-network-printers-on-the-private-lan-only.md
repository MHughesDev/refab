# Network printers: the bridge reaches them on the private local network only, finds them by one-shot mDNS, and keeps their keys

## Status
Accepted (2026-12-03). Follows from ADR-0002 (the bridge only connects out), ADR-0011 and ADR-0020 (drivers behind transports), ADR-0028 (one install on the PC, rule 4) and ADR-0038 (the address rules for the Assistant's endpoint). Implemented by M2-02, M2-03 (the drivers and transports) and M2-04 (the bridge core, the server and the apps).

## Context and Problem Statement
M2 adds printers the bridge reaches over the network: Klipper through Moonraker and printers run by OctoPrint. Until now the bridge only spoke to a USB serial port and to the server on 127.0.0.1. A network printer is an address someone typed or one the bridge found, and both may point anywhere: at a router's admin page, a cloud metadata address, the server's own listener, or a host on the internet. Moonraker may need an API key and OctoPrint always does; those keys are secrets (rule 5). Addresses change under DHCP, and an OctoPrint at an old address may be another machine now. How does the bridge find, add and keep talking to a network printer without breaking rule 4 (nothing exposed, nothing beyond the private LAN), rule 5 (secrets) or rule 6 (agents)?

## Decision Drivers
- Rule 4: the bridge never listens and never reaches beyond the PC and the private local network.
- Rule 5: API keys are stored with DPAPI on the PC, never logged, never returned.
- Rule 6: an agent never sees a key and never chooses an address.
- A printer whose address changed must never inherit another printer's profile, caps or approvals by accident.
- The same address rules everywhere (the LAN listener, the Assistant's endpoint), so there is one rule to test.

## Considered Options
- **Discovery:** one-shot mDNS/DNS-SD queries from an ephemeral port (chosen); a full mDNS responder/browser bound to UDP 5353; a sweep of the local /24; SSDP.
- **Addresses:** private-network addresses only, checked on every connection after the bridge's own lookup (chosen); any address the person types; IP literals only.
- **Keys:** entered only in human-only UI, relayed once, held by the bridge (chosen); held by the server; typed in the chat.
- **Changed addresses:** match Moonraker by the identity it reports, OctoPrint by its address only and ask the person when what it reports changed (chosen); follow any device at the same address; follow a matching identity automatically.

## Decision Outcome
1. **Private addresses only.** The bridge connects to a network printer only at an IPv4 address in 10/8, 172.16/12 or 192.168/16, or an IPv6 address in fc00::/7, the ranges the server's local-network listener may bind (`safety-policy.md`, "Two listeners"). Loopback, link-local (169.254/16, fe80::/10), shared (100.64/10), multicast, broadcast, unspecified and public addresses are refused, and so is an address and port of the server's own listeners. An IPv4-mapped IPv6 address is checked as IPv4. The bridge resolves a name itself, checks every address it got (one outside the ranges refuses the name), and connects only to an address it checked, with no second lookup. It never follows a redirect, uses no proxy and keeps no cookies. One function in the driver transports holds the rule, and the bridge core calls the same function before it hands an address to a driver. The server checks an address literal when it is saved; the bridge checks every connection.
2. **The bridge never listens.** Discovery sends one-shot mDNS queries (RFC 6762 §5.1) for `_moonraker._tcp.local` and `_octoprint._tcp.local` from a UDP socket on an ephemeral port, only on interfaces whose address is private (and in `bridge.discovery.networks` when that is set), and reads the unicast answers responders send to that port (§6.7) for the scan's window, then closes the socket. It never binds UDP 5353, never answers a query and never advertises itself. A found service is identified by a read-only request to it (the driver's identification, no key) before it is shown. There is **no subnet sweep**: a printer that does not advertise is added by the address a person types, which is probed once. `_http._tcp` is not browsed: it would make the bridge probe every web server on the network.
3. **Keys are secrets of the bridge.** Moonraker's optional API key and OctoPrint's API key travel as the printer's access code: typed only in human-only UI (the tray's own field, the phone's `SecureInput`, the add form), relayed by the server once inside `printer.add` or `printer.update`, stored by the bridge with DPAPI, sent by the driver only in `X-Api-Key` to the printer's checked address, never logged, never returned by any route, never in a report, never in `config.sync`, never seen by an agent. Adding a network printer first checks the key against the printer; a key that does not work stores nothing.
4. **Identity and changed addresses.** A printer whose driver reports a stable identity (Moonraker, from `machine.system_info`) is known by it: its discovery key is built from the identity, a scan finds it again at a new address and the app offers the new address to the person, who changes the connection with one tap. At its stored address, a Moonraker that reports another identity is refused (`different_printer`) and never driven. OctoPrint reports no identity, so it is known by its address alone; when what it reports about the printer (firmware name, build volume, machine type) changes, the server holds the printer (`identity_check`): no start, heat or move until a person confirms it is the same printer. Following an address or confirming a printer is always a person's act, because the connection is a safety key and an identity in a broadcast can be spoofed.

The exact rules are in `docs/specs/printers-api.md` ("Network printers (M2)"), `bridge-hub-protocol.md` ("Network printers (M2)") and `safety-policy.md` ("Network printers (M2)").

### Consequences
- **Good:** a typed address, a hostile mDNS answer or a DNS name cannot send the bridge, or a key, beyond the private local network or back to the server.
- **Good:** the PC opens no port for discovery; Windows lets the unicast answers back in for a short window after the multicast query, so no firewall rule is needed (proved only on Windows).
- **Good:** a key is never in the server's database, a log, a back-up or a model's context.
- **Bad:** a printer that does not advertise over mDNS must be typed in, and a printer on a link-local or shared (CGNAT) address cannot be used. Both are deliberate.
- **Bad:** an OctoPrint replaced at the same address by an identical machine with the same reports is not noticed. The bridge's gate (caps, idle, scan) and the person's approval still apply to it.
- **Bad:** keys travel in clear HTTP on the local network unless the printer offers HTTPS with a certificate the PC trusts. That is how these printers work; the key never leaves the private network.
