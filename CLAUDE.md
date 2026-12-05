# Working in this repo

Read `README.md`, `docs/architecture.md` and `docs/roadmap.md` before starting work. Specs in `docs/specs/` are the contract; code follows them, and a spec change comes before a code change.

## Non-negotiable safety rules
These protect real machines that heat to 250 °C and move on their own.
1. **No physical action without authorization.** Starting a print, heating, moving axes or sending raw G-code must pass the approval and permission checks in `docs/specs/safety-policy.md`, in the server **and** again in the bridge's local gate.
2. **Commands expire and run once.** Every command carries an ID and an expiry. The bridge rejects expired or duplicate commands and never replays old commands after reconnecting.
3. **The bridge enforces local limits even if the server is wrong:** temperature caps, printer idle, allowed command set, G-code scan, and bed-clear. Bed-clear is either a person's confirmation for this print, or, under Auto-approve, the user's standing acknowledgment, accepted only where the user has also ticked "Allow auto-approve" for that printer in the tray app on the PC itself. Resuming after a fault always needs a person (ADR-0023).
4. **Printers and the PC are never exposed to the internet.** The bridge only connects out, to the server on 127.0.0.1. The server's TCP listeners are only 127.0.0.1 and the PC's private local network, never a public interface. The one exception is the remote link (ADR-0055): off by default and turned on only by a person in the Windows app, it answers nothing on its UDP port until a paired phone's knock, accepts only paired phones' keys, and serves only the phone surface behind the same HTTPS and credential; only it may map a router port. A phone can do nothing until it is paired with the QR code in the tray (ADR-0028).
5. **Secrets** (printer access codes, API keys, tokens) are stored encrypted (Windows DPAPI on the PC), never logged, never committed.
6. **Agents cannot change safety settings or permissions**, including the approval mode, and that includes our own Refab Assistant. Only the user can, through human-only UI in the app on a paired phone or in the tray app on the PC. Approve/Deny, Cancel, Stop, the kill switch and secrets never pass through any agent (ADR-0021, ADR-0022).

## Engineering conventions
- **Monorepo**, layout in `README.md`. **Languages (ADR-0014):** Rust for the core (the server: API, MCP server, Device Hub; the bridge; protocol types); Python only where its libraries are needed (geometry/CAD/photogrammetry workers); TypeScript + React for user interfaces (Android app, bridge tray UI, later web). Shared message types are defined in Rust in `packages/protocol` and exported as JSON Schema + generated TypeScript for the app and workers.
- **Decisions:** any significant architectural choice gets an ADR in `docs/decisions/` (MADR format, next number, status set). Supersede, don't edit, accepted ADRs.
- **Printer brands** are added only as a new driver module implementing `docs/specs/printer-driver-interface.md`. No brand-specific code outside driver modules.
- **One tool layer, two thin adapters:** the MCP server and the in-app Refab Assistant expose the same tools, defined once over the application services. No business logic in either adapter (ADR-0012, ADR-0021). The app's agent cards use A2UI v1.0 (ADR-0022).
- **Single install, no accounts (ADR-0028):** no users, sign-up or `account_id`; one data set per install, in SQLite and a files folder on the PC.
- **Licensing (open source, MIT; ADR-0030):** Refab's own code is MIT (`LICENSE`); follow `docs/licensing.md` for dependencies. Everything we ship is distributed (ADR-0028): nothing GPL, LGPL or AGPL anywhere in it, server included, apart from Open CASCADE as replaceable libraries under ADR-0032. AGPL slicers are never bundled or downloaded by us; Refab only calls one the user installed, unmodified, through its command line. Never copy code from AGPL projects (Kiln, Obico, OctoPrint). New dependencies outside the policy need an ADR.
- **Tests:** drivers get tests against simulated printers (a fake Marlin serial device, recorded Moonraker responses). Safety checks get explicit unit tests for every rule.
- Keep docs current: if behavior changes, update the spec in the same change.

## v1 scope reminders
Local only: one install on the control PC, no cloud, no accounts; the phone works on the same local network (ADR-0028). Android + Windows only. No iOS, no macOS. USB (Marlin) + Wi-Fi printers. Multi-printer fleets from day one. Photos → CAD is core to v1 and runs on the PC (ADR-0031, milestone P1); the model never writes code that runs.
