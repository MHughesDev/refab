# P1-14 · App: the Projects screens

**Milestone:** P1 · **Status:** planned · **Depends on:** [M1-24](m1-24-app-design-pass-minimal-and-intuitive.md), [P1-13](p1-13-projects-in-the-server.md)

## Goal
The menu's Projects (ADR-0033): every saved project, newest first, and a project's page with its photos, renders, files, versions, notes (edit and delete the person's own) and print jobs; export a project; `Ask about this project` fills the composer.

## Owns (may create and change)
- apps/mobile/src/ui/** (the Projects screens and the menu entry only)
- apps/mobile/src/api/** (the projects reader)
- apps/mobile/test/**

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- apps/mobile/** and apps/bridge/** unless listed (M1-21 and the tray are in flight)
- Safety settings, approval or permission code paths (CLAUDE.md rules 1-6)
- services/**

## Implements
- [app-ui](../specs/app-ui.md)
- `projects.md` (new, written by P1-01)

## Decisions it follows
- [ADR-0029](../decisions/0029-chat-first-app-with-a-minimal-ui.md)
- [ADR-0033](../decisions/0033-saved-projects-and-detected-printer-profiles.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `projects_screen_lists_newest_first`
- [ ] `project_page_shows_files_by_role`
- [ ] `ask_about_this_project_fills_the_composer`
- [ ] `project_screens_have_no_create_or_print_action`
- [ ] the parity test still passes
- [ ] `just check`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- app-ui.md if needed
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`app-projects`
