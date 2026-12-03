# G-02 · Real time zones for allowed hours, and the Assistant slices per piece

**Milestone:** M1 gaps · **Status:** planned · **Depends on:** M1-10, M1-17, P1-10, P1-21

## Goal
1. **Time zones.** The policy knows only `UTC` and `Etc/GMT±N`; any other IANA zone refuses starts while an allowed-hours or schedule limit is set (`time_zone_unknown`, fails closed). Add a time-zone database so the install's `time_zone` (default from the PC) works for every IANA zone, including daylight-saving changes. Prefer `jiff` with its bundled tzdb (check the licence and the tzdb data licence against docs/licensing.md; pin versions; if Windows can supply the zone through the OS instead, compare and choose, writing the reason in an ADR if it is a new dependency of note). The policy's `Facts` keep receiving a worked-out local time from the caller; the caller does the conversion. Keep failing closed for an unknown zone name.
2. **Slicing per piece.** A split design's whole plate may not fit the printer. When the plate does not fit (or `fits_target` is false for the plate but true for each piece), the Assistant must slice per piece, not the plate: make the tool layer's `slice` result say why it refused the plate (a code the Assistant reads), and make the Assistant's instructions (its system prompt / tool descriptions, in `services/api/src/assistant/` and `mcp-tools.md`) say to slice each piece in that case. No change to approval: every piece is still an approved design output (P1-24).

## Owns (may create and change)
- services/api/crates/policy/** (only the time zone conversion helpers, if they live there) and the caller that builds `Facts` (services/api/src/jobs/** or wherever local time is worked out)
- services/api/src/slicing/** (the plate-does-not-fit refusal), services/api/src/tools/** (the `slice` description and result), services/api/src/assistant/** (instructions only)
- docs/specs/configuration.md (`time_zone`), safety-policy.md (only the time zone line), mcp-tools.md (`slice`), photos-to-cad.md (only slicing per piece), job-lifecycle.md if a reason code is added
- Cargo.lock, docs/licensing.md (only if a dependency row is needed), docs/decisions/ (one new ADR if needed)

## Must not touch
- The approval, gate and permission logic beyond the time conversion (rules 1-6)
- Slicing's approval checks (P1-24/P1-25)
- Accepted ADRs

## Done when (proof)
- [ ] `allowed_hours_in_europe_london_across_the_dst_change`, `allowed_hours_in_america_los_angeles`, `unknown_zone_still_fails_closed`
- [ ] `plate_too_big_is_refused_with_slice_pieces_instead`, `assistant_instructions_say_slice_each_piece`
- [ ] `just check` passes; no new warnings; licences checked, pinned
