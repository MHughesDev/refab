# G-09 · Assistant recovery, a capped LAN handshake, the grant's printers, a bed-clear card, allowed macros, and tooling

**Milestone:** M2 gaps · **Status:** planned · **Depends on:** M1-14, M1-16, M1-21, W-03

## Goal
1. **Assistant recovery.** On a 400 saying a thinking block does not belong to this conversation (`assistant/claude.rs` maps every 400 to `Rejected`), strip the thinking blocks from the history sent and retry once; a second failure is the ordinary error. Test with the fake model.
2. **Cap LAN TLS handshakes.** `listen/tls.rs` spawns a handshake task per accept with a 10 s timeout and no cap. Add a semaphore (e.g. 32 concurrent handshakes; over it, the connection is dropped at once) so a flood on the private network can't exhaust the server. Test it.
3. **A removed phone's open app socket is closed.** The mechanism exists (`listen/conns.rs` `close_phone`); add the missing test that an open WebSocket closes when its phone is removed.
4. **The grant's printers in the tray.** `apps/bridge/ui/src/components/Grants.tsx` creates every grant with no printer allow-list. Add a printer picker (`All printers` default, or chosen ones) to grant creation, and show it on each grant (person-only UI, as today).
5. **Bed-clear in the chat.** A job waiting for bed-clear has no card the Assistant can place; only the in-app event shows `Confirm and start`. Add a `BedClearCard` (human-only: the confirm is a person's press, never an agent action) to the catalog, placed by the server when a tool result shows `awaiting_bed_clear` like the approval card, and keep the three human-only lists in sync (`refab-catalog.ts`, `cards.rs`, the bridge's derived list; test `human_only_lists_match_the_app_catalog`). Spec in `app-socket.md` and `app-ui.md`.
6. **Allowed macros, person-only UI.** G-07 adds the printer safety key `safety.allowed_macros` (names of Klipper macros a person allows). Add its editor to the window's printer page safety section (person-only, a press; a name is 1–64 of `A-Z 0-9 _`, uppercase shown) and a read-only line on the phone's printer settings; an agent can never set it. If G-07 is not merged when you start, build against the key as `configuration.md` describes in this file's goal and the orchestrator reconciles.
7. **Tooling.** Add a Gradle/Maven licence check for the APK's Java/Kotlin dependencies to `.github/license-allowlists/check_licenses.py` (from the Gradle dependency report or the CI APK build's output; if it needs the Android build, make it a CI step in the Android job and document it; it must fail on GPL/LGPL/AGPL/unknown). Make `apps/mobile/src/a2ui` pass strict `tsc` (drop `noCheck`, include it in `tsconfig.json`) and fix what that shows.

## Owns (may create and change)
- services/api/src/assistant/** (claude.rs recovery, cards.rs BedClearCard and tests), services/api/src/listen/** (tls.rs cap, tests)
- apps/mobile/src/a2ui/**, apps/mobile/src/ui/** (bed-clear card wiring, macros line), apps/mobile/tsconfig*.json, apps/mobile/test/**
- apps/bridge/ui/** (Grants, printer safety section), apps/bridge/crates/core/** only for the derived human-only list if it must change (coordinate: G-07 owns the rest of core)
- .github/license-allowlists/**, .github/workflows/ci.yml (the Android licence step only), justfile (its recipe only), docs/licensing.md
- docs/specs/app-socket.md, docs/specs/app-ui.md, docs/specs/desktop-app.md (as built)

## Must not touch
- Policy, gate, fleet, jobs code (G-07, G-08); approval logic itself
- Accepted ADRs

## Done when (proof)
- [ ] `thinking_mismatch_strips_and_retries_once`
- [ ] `lan_handshakes_are_capped`, `removing_a_phone_closes_its_app_socket`
- [ ] Window tests: grant with chosen printers; allowed macros editor (person press only)
- [ ] `bed_clear_card_is_human_only_and_placed_for_awaiting_bed_clear`; human-only lists match
- [ ] Gradle licence check runs (or its CI step exists, documented); `apps/mobile` strict tsc includes a2ui
- [ ] `just check` passes
