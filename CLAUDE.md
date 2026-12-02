# Working in this repo

Read `README.md`, `docs/architecture.md` and `docs/roadmap.md` before starting work. Specs in `docs/specs/` are the contract; code follows them, and a spec change comes before a code change.

## Non-negotiable safety rules
These protect real machines that heat to 250 °C and move on their own.
1. **No physical action without authorization.** Starting a print, heating, moving axes or sending raw G-code must pass the approval and permission checks in `docs/specs/safety-policy.md`, in the cloud **and** again in the bridge.
2. **Commands expire and run once.** Every command carries an ID and an expiry. The bridge rejects expired or duplicate commands and never replays old commands after reconnecting.
3. **The bridge enforces local limits even if the cloud is wrong:** temperature caps, printer idle, bed-clear confirmation, allowed command set, G-code scan.
4. **Printers are never exposed to the internet.** Bridges only make outbound connections.
5. **Secrets** (printer access codes, API keys, tokens) are stored encrypted (Windows DPAPI on the bridge, a secrets manager in the cloud), never logged, never committed.
6. **Agents cannot change safety settings or permissions.** Only the user can, through the app.

## Engineering conventions
- **Monorepo**, layout in `README.md`. **Languages (ADR-0014):** Rust for the core (cloud API, MCP server, Device Hub, bridge, protocol types); Python only where its libraries are needed (geometry/CAD/photogrammetry workers); TypeScript + React for user interfaces (Android app, bridge tray UI, later web). Shared message types are defined in Rust in `packages/protocol` and exported as JSON Schema + generated TypeScript for the app and workers.
- **Decisions:** any significant architectural choice gets an ADR in `docs/decisions/` (MADR format, next number, status set). Supersede, don't edit, accepted ADRs.
- **Printer brands** are added only as a new driver module implementing `docs/specs/printer-driver-interface.md`. No brand-specific code outside driver modules.
- **The MCP server is a thin layer** over the same application services the app uses. No business logic in MCP handlers.
- **Multi-tenant:** every table and query is scoped by `account_id`.
- **Licensing (subscription product):** follow `docs/licensing.md`. Nothing GPL/AGPL in the bridge or mobile app (they're distributed). In the cloud, GPL libraries only unmodified, and AGPL tools (OrcaSlicer, OpenMVS) only unmodified as separate processes. Never copy code from AGPL projects (Kiln, Obico, OctoPrint). New dependencies outside the policy need an ADR.
- **Tests:** drivers get tests against simulated printers (a fake Marlin serial device, recorded Moonraker responses). Safety checks get explicit unit tests for every rule.
- Keep docs current: if behavior changes, update the spec in the same change.

## v1 scope reminders
Android + Windows only. No iOS, no macOS. USB (Marlin) + Wi-Fi printers. Multi-printer fleets from day one.
