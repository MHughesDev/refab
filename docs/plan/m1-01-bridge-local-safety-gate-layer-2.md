# M1-01 · Bridge local safety gate (layer 2)

**Milestone:** M1 · **Status:** planned · **Depends on:** [M0-03](m0-03-packages-protocol-v0-types-token-schema.md), [M0-04](m0-04-packages-config-schema-v0-fields-owners.md)

## Goal
Implement every rule of the bridge local gate as pure functions over a command, the local context and `now`, with a persistent dedupe store and the G-code scanner, so no command reaches a driver without passing all of them.

## Owns (may create and change)
- apps/bridge/crates/gate/**
- docs/specs/safety-policy.md (G-code scan list only)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- Other bridge crates
- packages/*

## Implements
- [safety-policy › Bridge local gate (layer 2)](../specs/safety-policy.md)
- [safety-policy › Action classes](../specs/safety-policy.md)
- [bridge-hub-protocol › Delivery rules (ADR-0003)](../specs/bridge-hub-protocol.md)

## Decisions it follows
- [ADR-0003](../decisions/0003-commands-expire-and-are-idempotent.md)
- [ADR-0005](../decisions/0005-three-layer-safety-enforcement.md)
- [ADR-0015](../decisions/0015-cloud-signed-approval-tokens-minted-at-start.md)
- [ADR-0016](../decisions/0016-command-lifetime-bounds-and-persistent-dedupe.md)
- [ADR-0018](../decisions/0018-crate-layout-and-module-boundaries.md)
- [ADR-0023](../decisions/0023-auto-approve-with-cloud-and-bridge-opt-in.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] Rule 1: `expired_rejected`, `expires_at_boundary`, `lifetime_over_10_min_rejected`
- [ ] Rule 2: `duplicate_rejected`, `dedupe_survives_restart` (file store reopened), `lost_store_rejects_commands_older_than_start`, `ids_recorded_on_reject_too`
- [ ] Rule 3 clock: `unknown_offset_blocks_start_heat_move_resume`, `skew_over_30s_blocks`, `skew_never_blocks_pause_cancel_estop`
- [ ] Rule 4 synced settings: `no_config_blocks_physical`, `no_config_allows_stop_direction`, `unsynced_change_cannot_loosen_limit`
- [ ] Rule 5 allowed set: `disallowed_type_rejected`, `raw_gcode_off_by_default`, `raw_gcode_when_enabled`
- [ ] Rule 6 token: `token_missing`, `bad_signature`, `unpinned_key`, `wrong_device`, `wrong_printer`, `wrong_job`, `wrong_hash`, `expired`, `reused` — each rejected; `valid_token_passes`; the same on `job.resume` after a fault
- [ ] Rule 7 bed-clear and auto-approve: `required_and_missing_rejected`, `required_and_per_print_confirmation_passes`, `not_required_passes`, `standing_token_without_local_opt_in_rejected`, `standing_token_with_cloud_mode_off_rejected` (= S11 `after_auto_approve_off_standing_token_rejected`), `standing_token_with_both_switches_passes`
- [ ] Rule 8 state and fault resume: `start_requires_idle`, `heat_move_require_idle_or_paused`, `standing_token_printer_not_idle_rejected_retryable` (S7), `fault_pause_resume_without_human_token_rejected` (S8; standing token or none rejected, human token passes), `plain_pause_resume_needs_no_token`
- [ ] Reasons: `retryable_vs_final_reasons_match_spec` (printer_not_idle, clock_skew, settings_not_synced are retryable; the rest final)
- [ ] Reconnect (S9): `expired_commands_after_reconnect_rejected`, `duplicate_after_reconnect_rejected`
- [ ] Rule 9 caps: `temp_over_user_cap_rejected`, `temp_over_printer_max_rejected`, `at_cap_passes`
- [ ] Scan: `hash_mismatch_rejected`; `M104/M109/M140/M190 over cap rejected`; `M500/M502/M303/M112 rejected unless enabled`; `standing_token_gcode_scan_violation_rejected_final` (S7); `standing_token_file_temps_over_token_limits_rejected`; every command on the spec list has a test; comments, checksums and lowercase handled; proptest: random input never panics
- [ ] Expiry and dedupe apply to stop-direction commands too (a stale cancel must not stop a later print): `stale_cancel_rejected`
- [ ] `cargo clippy -D warnings` clean; no I/O except the dedupe store implementation
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- safety-policy.md: the exact G-code scan list (blocked commands, and which are allowed by user opt-in) written into the spec first
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`bridge-gate`, `gate-expiry`, `gate-dedupe`, `gate-clock`, `gate-config`, `gate-allowed`, `gate-token`, `gate-bedclear`, `gate-state`, `gate-temps`, `gate-scan`, `gate-verdict`

## Notes
- All ten rules are built in M1, including the standing-token path of rule 7, so the bridge refuses standing tokens from day one. The cloud starts minting them in M2.
