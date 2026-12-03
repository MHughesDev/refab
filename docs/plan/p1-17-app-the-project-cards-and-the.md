# P1-17 · App: the project cards and the person's project controls

**Milestone:** P1 · **Status:** planned · **Depends on:** [P1-14](p1-14-app-the-projects-screens.md), [P1-11](p1-11-app-capture-and-3d-preview-cards.md)

## Goal
The human-only `ProjectCard` and `ProjectImportCard` of `app-socket.md` (rename, archive, export, delete, edit or delete a note, import), placed by the card builder from `get_project` and a refused `request_project_change`; the same controls on the Projects screens P1-14 built; a binary download through the pinned transport for Export (and for the photos and thumbnails P1-14 shows as marks), with the system share sheet.

## Owns (may create and change)
- apps/mobile/src/a2ui/** (the two cards; catalog lines)
- apps/mobile/src/ui/** (the controls on the Projects screens only)
- apps/mobile/src/api/** and packages/client/** (binary download; the project change calls)
- apps/mobile/modules/refab-pinned-http/** (a binary body, if the native module needs it)
- apps/mobile/package.json (a share sheet, allowed licence)
- apps/mobile/test/**
- docs/specs/app-ui.md and app-socket.md (as built)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- apps/mobile/** and apps/bridge/** unless listed (M1-21 and the tray are in flight)
- Safety settings, approval or permission code paths (CLAUDE.md rules 1-6)
- services/**

## Implements
- [app-socket › Cards](../specs/app-socket.md)
- [projects](../specs/projects.md)
- [app-ui](../specs/app-ui.md)

## Decisions it follows
- [ADR-0022](../decisions/0022-a2ui-for-agent-rendered-cards.md)
- [ADR-0029](../decisions/0029-chat-first-app-with-a-minimal-ui.md)
- [ADR-0033](../decisions/0033-saved-projects-and-detected-printer-profiles.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `project_controls_need_the_persons_tap` (no agent path completes them)
- [ ] `delete_asks_naming_what_goes`
- [ ] `export_downloads_over_the_pinned_connection_only`
- [ ] `parity_rows_for_project_controls_have_a_chat_path`
- [ ] `just check` and `just licenses`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- app-ui.md
- app-socket.md
- (no architecture parts)

## Notes
- Found by P1-14: the plan gave P1-14 the project cards in app-socket.md, but not the A2UI paths; this package closes that gap.
