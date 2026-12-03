# W-03 · Windows app: shell, Home, Printers and the printer page

**Milestone:** W · **Status:** planned · **Depends on:** [W-02](w-02-packages-client-one-api-client-status.md), [M1-22](m1-22-printer-profile-detect-report-and-store.md)

## Goal
Turn the tray window into the full app of `docs/specs/desktop-app.md` (ADR-0035): the sidebar shell with counts, the PC panel and `Stop everything`; the Rust command layer that calls the server on 127.0.0.1 with the tray credential (never in the web view), refuses human-only commands without user activation, and is the only thing the web view can call (CSP and capability file); Home (Needs your OK with Approve/Not now and the bed-clear tick, printer cards, Today, This PC); Printers (table, Add printer in two steps); the printer page (status, temperature chart, controls, Up next, Recent prints, This printer with sources, Safety with the tray-only auto-approve tick greyed until M2, Connection, Remove printer). Everything the M1-06 window had moves in, nothing is lost. Close hides; Quit asks while a printer is active.

## Owns (may create and change)
- apps/bridge/ui/** (the window)
- apps/bridge/src-tauri/src/** (commands, window and tray behaviour; not the updater)
- apps/bridge/src-tauri/capabilities/**, tauri.conf.json (window, CSP)
- apps/bridge/ui/package.json (react-router or similar, MIT; a chart: a small SVG of our own, no chart library needed)
- docs/specs/desktop-app.md (as built)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- Safety settings, approval or permission code paths in the server or the bridge gate (CLAUDE.md rules 1-6)
- services/** (call the API as it is; if a route is missing, stop and ask)
- apps/bridge/crates/**
- apps/mobile/**
- packages/protocol/**

## Implements
- [desktop-app](../specs/desktop-app.md)
- [app-ui › Printers and the printer page](../specs/app-ui.md)
- [printers-api](../specs/printers-api.md)
- [jobs-api](../specs/jobs-api.md)
- [safety-policy › Human-only actions](../specs/safety-policy.md)
- [supervision-channel](../specs/supervision-channel.md)

## Decisions it follows
- [ADR-0019](../decisions/0019-bridge-ui-tauri.md)
- [ADR-0023](../decisions/0023-auto-approve-with-cloud-and-bridge-opt-in.md)
- [ADR-0028](../decisions/0028-local-only-single-install-no-accounts.md)
- [ADR-0033](../decisions/0033-saved-projects-and-detected-printer-profiles.md)
- [ADR-0035](../decisions/0035-windows-app-is-the-full-control-centre.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `tray_credential_never_reaches_webview` (IPC payload scan)
- [ ] `human_only_commands_refuse_without_activation` (Stop, kill switch, Approve, Not now, Cancel, Remove, auto-approve tick)
- [ ] `csp_and_capabilities_allow_only_bundle_and_listed_commands`
- [ ] `close_hides_and_server_keeps_running`
- [ ] `quit_asks_while_a_printer_is_active`
- [ ] `printer_page_shows_profile_with_sources`
- [ ] `auto_approve_tick_off_needs_click_greyed_until_m2`
- [ ] `no_ids_or_state_names_in_page_text`
- [ ] every M1-06 test still passes
- [ ] `just check`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- desktop-app.md
- hardware-test-install.md (the Windows steps)
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`win-shell`, `win-home`, `win-printers`, `win-commands`

## Notes
- Reference screens: docs/design/app-screens/Desktop*.dc.html, read as text for words, sizes and colours. Build in React DOM with packages/client; no UI framework.
- Safety: every command that acts on a printer goes to the server's existing person routes; the window adds no new path to a printer.
