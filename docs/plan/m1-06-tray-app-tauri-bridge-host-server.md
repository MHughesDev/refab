# M1-06 · Tray app (Tauri): bridge host, server supervisor, pairing

**Milestone:** M1 · **Status:** planned · **Depends on:** [M1-05](m1-05-bridge-core-printers-jobs-cache-settings.md), [M1-07](m1-07-server-foundation-sqlite-printers-settings-files.md), [M1-16](m1-16-phone-pairing-lan-listener-and-agent.md)

## Goal
The one app the user installs and opens: hosts the bridge core, starts with Windows, supervises the `refab-api` server as a child process (start, health check, restart, migrations at start-up and never mid-print), pairs the bridge with it over 127.0.0.1 without typing, shows the phone-pairing QR code and the list of paired phones (remove), printers and status, local access-code entry, the per-printer "Allow auto-approve" box (off, and greyed until M2), Stop Printer and the kill switch for a person at the PC, and logs.

## Owns (may create and change)
- apps/bridge/src-tauri/**
- apps/bridge/ui/**
- Cargo.toml (the `apps/bridge/src-tauri` member line only)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- apps/bridge/crates/**
- services/api (call its local API)

## Implements
- [architecture › 3. Components](../architecture.md)
- [bridge-hub-protocol › Authentication and pairing](../specs/bridge-hub-protocol.md)

## Decisions it follows
- [ADR-0019](../decisions/0019-bridge-ui-tauri.md)
- [ADR-0023](../decisions/0023-auto-approve-with-cloud-and-bridge-opt-in.md)
- [ADR-0028](../decisions/0028-local-only-single-install-no-accounts.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] vitest component tests: access code field never echoed to logs, `allow_auto_approve_defaults_off_and_needs_a_click`, `pairing_qr_shows_expiry_and_refreshes`, `paired_phone_can_be_removed`
- [ ] Rust: `server_supervised_and_restarted_after_crash`, `migrations_never_run_mid_print`, `bridge_pairs_with_local_server_on_loopback`
- [ ] Windows CI builds an unsigned installer artifact that contains the server binary
- [ ] npm licence check passes
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`tray-ui`
