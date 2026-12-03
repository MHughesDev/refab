# G-04 · A version on the printer profile, so a stale edit is refused

**Milestone:** M1 gaps · **Status:** planned · **Depends on:** G-01, M1-23, M2-04

## Goal
The printer profile (`GET /v1/printers/{id}/profile`, `printers-api.md` "Printer profile") has no `version`, and the clients' profile and catalog changes (`packages/client/src/status/profile.ts` `profileChange`/`catalogChange`) send no `base_version`, so two editors (the phone and the window, or a person and an applied proposal) can overwrite each other silently. Give `{profile}` the `version` its settings layer already has, have every profile change send `base_version`, and answer a stale one with the same `409 version_conflict` (with the values now) the configuration API uses (`configuration.md`). Update the phone's Add printer and profile views and the window's Add printer and profile form to send it, and on a conflict show the values now and let the next Save use the new version (as the proposal card already does).

## Owns (may create and change)
- services/api/src/fleet/profile.rs and its tests
- packages/client/src/status/profile.ts (+ tests)
- apps/mobile/src/ui/AddPrinter.ts, apps/mobile/src/a2ui/native/refab-views.ts (only the profile paths), apps/mobile/test/**
- apps/bridge/ui/src/pages/AddPrinter.tsx, apps/bridge/ui/src/pages/ProfileForm.tsx (or wherever the profile form is), apps/bridge/ui/test/**
- docs/specs/printers-api.md ("Printer profile" only)

## Must not touch
- Safety, approval or permission code; the gate; drivers
- apps/bridge/ui/src/server.ts and assistant code (G-05), projects and compute code (G-06)
- Accepted ADRs

## Done when (proof)
- [ ] `profile_has_a_version`, `profile_change_with_a_stale_base_version_is_a_conflict`, `profile_change_without_base_version_is_bad_request` (or accepted, as the spec you write says; say which)
- [ ] Client, phone and window tests: the change sends `base_version`; a conflict shows the values now and the next Save uses that version
- [ ] `just check` passes
