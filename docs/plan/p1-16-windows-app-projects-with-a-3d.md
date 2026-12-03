# P1-16 · Windows app: Projects with a 3D view

**Milestone:** P1 · **Status:** planned · **Depends on:** [P1-13](p1-13-projects-in-the-server.md), [W-03](w-03-windows-app-shell-home-printers-and.md)

## Goal
The Projects page of `desktop-app.md` on the server's project routes (P1-13): the grid with Archived, a project page with a 3D view of STL/3MF and the latest design version (three.js, MIT), photos, design versions with the human-only `Approve for printing`, files with `Show in folder`, notes, prints; Rename, Archive, Export… (save dialog), Import…, Delete with confirmation.

## Owns (may create and change)
- apps/bridge/ui/src/projects/** (new)
- apps/bridge/src-tauri/src/** (project commands, the save/open dialogs)
- apps/bridge/ui/package.json (three, MIT)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- apps/mobile/** and apps/bridge/** unless listed (M1-21 and the tray are in flight)
- Safety settings, approval or permission code paths (CLAUDE.md rules 1-6)
- services/**

## Implements
- [desktop-app](../specs/desktop-app.md)
- [projects](../specs/projects.md)
- [jobs-api › Designs](../specs/jobs-api.md)

## Decisions it follows
- [ADR-0033](../decisions/0033-saved-projects-and-detected-printer-profiles.md)
- [ADR-0035](../decisions/0035-windows-app-is-the-full-control-centre.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `project_page_lists_files_by_role`
- [ ] `approve_for_printing_needs_a_click_and_latest_built_version`
- [ ] `import_refuses_bad_files_via_server`
- [ ] `delete_asks_naming_what_goes`
- [ ] `just check`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- desktop-app.md
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`win-projects`
