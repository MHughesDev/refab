# M1-23 · App: the printer profile form

**Milestone:** M1 · **Status:** planned · **Depends on:** [M1-21](m1-21-the-app-s-frame-around-the.md), [M1-22](m1-22-printer-profile-detect-report-and-store.md), [M1-24](m1-24-app-design-pass-minimal-and-intuitive.md)

## Goal
In the app (ADR-0033): Add printer step 2 (`Is this right?`, with the name editable) and the printer page's `This printer` section with every value's source, read from the profile endpoint; after a printer is added, the person sees a short form prefilled from what the printer reported and the matching catalog profile (build volume, nozzle diameter and material, levelling, extruder, the temperature caps), each value marked Detected, Catalog or Set by you; saving it is one settings change by the person. The same form is in the printer's settings to change later, and is the `SettingsCard` section the Assistant places from the chat.

## Owns (may create and change)
- apps/mobile/src/ui/** (the add flow and printer settings only)
- apps/mobile/src/api/** (the profile reader)
- apps/mobile/src/a2ui/** (the `SettingsCard` profile section only)
- apps/mobile/test/**
- docs/specs/app-ui.md (the add flow and parity rows)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- services/**
- apps/bridge/**
- packages/**

## Implements
- [app-ui](../specs/app-ui.md)
- [printers-api › Machine profiles](../specs/printers-api.md)
- [0033-saved-projects-and-detected-printer-profiles](../decisions/0033-saved-projects-and-detected-printer-profiles.md)

## Decisions it follows
- [ADR-0022](../decisions/0022-a2ui-for-agent-rendered-cards.md)
- [ADR-0029](../decisions/0029-chat-first-app-with-a-minimal-ui.md)
- [ADR-0033](../decisions/0033-saved-projects-and-detected-printer-profiles.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `profile_form_prefills_detected_then_catalog`
- [ ] `profile_form_marks_each_source`
- [ ] `profile_form_saves_as_one_person_change`
- [ ] `profile_form_in_printer_settings_matches_add_flow`
- [ ] `just check`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- app-ui.md (remove the `(M1-23)` tags from the two parity rows it builds)
- docs/plan/hardware-test-install.md (adding the Ender 3)
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`app-printer-form`
