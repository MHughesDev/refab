# G-01 · Rename a printer, match the catalog by machine type, and Settings › Slicer

**Milestone:** M1 gaps · **Status:** planned · **Depends on:** M1-19, M1-22, M1-23, P1-10, W-03, W-04

## Goal
Close three gaps found in review:
1. **Rename a printer.** There is no route to rename a printer; `identity.name` changes but `printer.name` does not. Add `PATCH /v1/printers/{id}` `{name}` (a person's action or an agent's set-up change? Decide by `safety-policy.md` "Setting classes": a name is a set-up value, not a safety one; an agent may propose it through the existing proposal path, a person sets it directly). One source of truth for the display name (derive from the profile's `identity.name` or keep `printer.name` and sync both; choose one, write it in `printers-api.md`). Add Rename on the phone's printer page and the window's printer page, and to the agent tools only through the existing set-up change path if the spec allows.
2. **Match the catalog by machine type.** A real Ender 3 over USB reports `MACHINE_TYPE` in M115, but the profile has no `machine_type`, so no catalog suggestion appears. Add `capabilities.machine_type` to the detected profile values (`printers-api.md` "Printer profile", `configuration.md`), report it from marlin_usb's existing M115 parse (in the bridge core's profile report, if the parse exists there; otherwise in the driver), and match the catalog on the longest match (so "Ender-3 V2" does not match "Ender 3"); add catalog entries for Ender 3 V2, Ender 3 S1, Ender 3 Pro if the catalog is data.
3. **Settings › Slicer.** The server has no route for the found slicer. Add `GET /v1/slicer` (found program, kind OrcaSlicer/PrusaSlicer, version, path, how it was found), `POST /v1/slicer/find` (search again: the standard install folders on Windows, then PATH) and `PUT /v1/slicer` `{path}` (a person's choice; the server checks it is an OrcaSlicer or PrusaSlicer executable by running its `--help`/version and refuses anything else; stored in the install config, replacing `REFAB_SLICER_PATH`, which stays as an override for development). Person-only (not agents: it chooses a program the PC runs). Build the window's Settings › Slicer (path, version, `Find again`, `Choose…` with a file dialog) and a read-only line on the phone.

## Owns (may create and change)
- services/api/src/fleet/** (rename), services/api/src/slicing/** (the slicer routes and finder), services/api/src/http/mod.rs (route lines), services/api/src/profiles/** or wherever the profile and catalog live
- apps/bridge/crates/core/** only for reporting `machine_type` in the profile report
- apps/mobile/src/** (printer page Rename, catalog match, Settings slicer line), apps/mobile/test/**
- apps/bridge/ui/** (printer page Rename, Settings › Slicer), apps/bridge/src-tauri/** only for the file dialog command (press-checked)
- packages/client/** (the new routes)
- docs/specs/printers-api.md (rename, machine_type), configuration.md (slicer path key), desktop-app.md (Settings › Slicer as built), app-ui.md (Rename), jobs-api.md or a slicing section (the slicer routes), mcp-tools.md only if a tool changes

## Must not touch
- Safety settings, approval or permission code paths (CLAUDE.md rules 1-6); the gate; drivers other than reading M115 already parsed
- The `moonraker`/`octoprint` drivers (M2-02, M2-03) and M2 spec sections (M2-01)
- Accepted ADRs

## Done when (proof)
- [ ] `rename_printer_changes_its_name_everywhere`, `agent_cannot_rename_directly` (or the proposal path, per the spec you write)
- [ ] `profile_reports_machine_type_from_m115`, `catalog_match_prefers_the_longest_machine_type`
- [ ] `slicer_find_and_choose`, `slicer_choose_refuses_a_program_that_is_not_a_slicer`, `slicer_routes_are_person_only`
- [ ] Phone and window tests for Rename and Settings › Slicer
- [ ] `just check` passes; no new warnings; licences as usual
