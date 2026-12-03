# M2-01 · Specs: network printers, discovery, the queue with routing, and auto-approve

**Milestone:** M2 · **Status:** planned · **Depends on:** M1 and P1 as merged

## Goal
Write the contract for the rest of M2 before any code, so M2-04 (add a network printer), M2-05 (queue and routing) and M2-06 (auto-approve) can be built in parallel from it. Specs only, plus ADRs where a decision is significant. Today the specs mention M2 in passing (`jobs-api.md` "Auto-approve (M1)", `desktop-app.md` "greyed until M2", the driver list, `configuration.md` "Routing rules"), but nothing says how a network printer is found, added and kept safe, how the queue picks a printer, or exactly how a standing token is minted and checked.

Decide and write down:
1. **Network printers, safely (rule 4).** The bridge connects out to printers on the private LAN only. Refuse public addresses (same private/link-local/CGNAT rules the server uses for its LAN listener and the Assistant's endpoint check), never UPnP, never listen. An address the person typed or a found one. Moonraker's optional API key and OctoPrint's API key are secrets: entered only in human-only UI (tray or paired phone), sent once to the bridge, stored with DPAPI in the bridge, never logged, never returned, never seen by an agent (rule 5, rule 6). A printer whose address changes (DHCP): how it is matched again (Moonraker `machine.system_info`/host id; OctoPrint has none: by address only, so a changed device at the same address must not inherit a profile silently).
2. **Discovery.** `discovery.scan` gains a network part: mDNS/DNS-SD browse on the private LAN (`_moonraker._tcp`, `_octoprint._tcp`, also `_http._tcp` with Moonraker/OctoPrint TXT if that is how they advertise; check), plus an optional probe of an address the person types. No subnet sweep by default (decide; if allowed, opt-in, rate-limited, private /24 only). Results in `printers-api.md` "Finding printers": kind, address, port, name, already-added mark.
3. **Adding one.** `POST /v1/printers` for `moonraker` and `octoprint`: fields, the probe-before-save step, which profile facts each driver detects (build volume from Klipper config, max temps from heater config, firmware), and how the person confirms them (`printers-api.md` "Printer profile"; Klipper's `max_temp` is not a safe cap on its own: the cap is the person's, defaulting to the lower of the two).
4. **The queue and routing.** `configuration.md` "Routing rules" made real: a job may name a printer or ask for "best available"; what "best" means (idle, material/nozzle match, build volume fits the plate, connected, not held, least queued), deterministic tie-break, and that routing never bypasses approval: the approval names the printer it will run on, and a re-route after approval needs a new approval (or, under auto-approve, a new standing-token check). Job states and transitions added to `job-lifecycle.md`; routes in `jobs-api.md`; the agent tools in `mcp-tools.md` (`request_print` with `printer: "best"`).
5. **Auto-approve.** Exactly when a start needs no person: the approval mode `auto_approve` set by a person, the per-printer tray tick `Allow auto-approve` (tray only), the standing bed-clear acknowledgment (person only, what it says, how long it lasts, what revokes it: a fault, a person's Cancel or Stop, kill switch, a setup value last written by an agent, `unconfirmed_setup_value`), the limits (max jobs per day, allowed hours, material, max print time, max temps). The standing token: who mints it (server, at idle, short expiry, one job, one printer), what the bridge gate checks again locally (the tick, the ack, idle, caps, G-code scan) so that a wrong server cannot start a print (rule 3). Resume after a fault always needs a person (ADR-0023). Make the existing `safety-policy.md` "Approval modes" text and `jobs-api.md` "Auto-approve" agree with it; list the new required test cases in `safety-policy.md` "Required test cases".
6. **Per-printer settings in the UI.** Which keys the phone and the window show per printer for M2 (approval mode, auto-approve limits, bed-clear acknowledgment), and which are human-only.

## Owns (may create and change)
- docs/specs/printers-api.md, bridge-hub-protocol.md, jobs-api.md, job-lifecycle.md, safety-policy.md, configuration.md, mcp-tools.md, app-ui.md, desktop-app.md, app-socket.md (only the M2 parts)
- docs/decisions/ (new ADRs, next numbers from 0045, MADR, status Accepted; add them to docs/decisions/README.md)
- docs/roadmap.md (M2 section only)

## Must not touch
- Any code
- docs/specs/printer-driver-interface.md driver sections `moonraker` and `octoprint` (M2-02 and M2-03 write those; you may reference them)
- The printer rename route in printers-api.md (G-01 adds it)
- Accepted ADRs (supersede, never edit)

## Decisions it follows
- ADR-0004, ADR-0021, ADR-0022, ADR-0023, ADR-0028, ADR-0037 and the ADRs on approval tokens and the gate (read docs/decisions/README.md)

## Done when (proof)
- [ ] Every point above is answered in a spec, with no "TBD" left in the M2 parts
- [ ] `safety-policy.md` "Required test cases" lists every new rule with a test name, for the server and for the bridge gate
- [ ] The spec-checking tests pass: `cargo test -p refab-api --lib spec` and `just check`
- [ ] A short section at the end of your report: the packages M2-04, M2-05, M2-06 as you would scope them (goal, owns, the test names), for the orchestrator to write
