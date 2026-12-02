# ML-01 · Local server host in the bridge

**Milestone:** ML · **Status:** planned · **Depends on:** [M1-05](m1-05-bridge-core-printers-jobs-cache-settings.md), [M1-06](m1-06-bridge-tray-ui-tauri.md), [M1-07](m1-07-api-foundation-accounts-fleet-settings-files.md)

## Goal
The bridge supervises the `refab-api` server and a bundled PostgreSQL 16 on the PC in local mode: start, health check, restart, migrations at start-up (never mid-print), a DPAPI `SecretStore`, the tray's human-only server-mode switch, and pairing with the local server over 127.0.0.1.

## Owns (may create and change)
- apps/bridge/crates/local-host/** (new crate `refab-local-host`)
- tools/check_boundaries.py (its ADR-0027 row)
- Cargo.toml (member line)
- apps/bridge/ui (server-mode switch and QR screen only)
- installer packaging of PostgreSQL and the server binary

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- services/api (ask ML-02)
- apps/bridge/crates/{gate,link,driver,drivers}

## Implements
- [architecture › Local server mode (ADR-0027)](../architecture.md)
- [configuration › Bridge (control device)](../specs/configuration.md)
- [bridge-hub-protocol › Authentication and pairing](../specs/bridge-hub-protocol.md)
- [safety-policy › Bridge local gate (layer 2)](../specs/safety-policy.md)

## Decisions it follows
- [ADR-0005](../decisions/0005-three-layer-safety-enforcement.md)
- [ADR-0018](../decisions/0018-crate-layout-and-module-boundaries.md)
- [ADR-0019](../decisions/0019-bridge-ui-tauri.md)
- [ADR-0027](../decisions/0027-local-server-mode-on-the-control-pc.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `server_mode_set_only_in_tray` (no config.sync or agent path changes it)
- [ ] `postgres_binds_loopback_only`
- [ ] `server_restarts_after_crash`
- [ ] `migrations_never_run_mid_print`
- [ ] `dpapi_secret_store_roundtrip` (Windows CI)
- [ ] `local_pairing_pins_local_token_keys`
- [ ] `gate_still_checks_commands_from_local_server` (expired start, standing token without local opt-in)
- [ ] PostgreSQL Windows binaries and every bundled library checked against docs/licensing.md and listed
- [ ] `just check` passes; no new warnings
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- licensing.md: PostgreSQL bundled libraries listed
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`local-mode`, `lm-host`, `lm-postgres`, `lm-secrets`

## Notes
- Needs the owner for a real Windows PC run before ML exits.
