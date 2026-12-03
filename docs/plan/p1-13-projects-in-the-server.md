# P1-13 · Projects in the server

**Milestone:** P1 · **Status:** planned · **Depends on:** [P1-01](p1-01-photos-cad-specs.md)

## Goal
Saved projects (ADR-0033, `projects.md`): the project folder and its `project.json` manifest, the SQLite index (rebuildable from the folders), files by role, notes (the project's memories), export and import as one `.refab` file, the API, and the tools `list_projects`, `get_project`, `create_project`, `add_project_note`. Deleting a project or a person's note is the person's.

## Owns (may create and change)
- services/api/src/projects/** (new)
- services/api/src/http/** (project routes only)
- services/api/src/tools/** (the project tools only)
- services/api/migrations/** (new files only)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- apps/mobile/** and apps/bridge/** unless listed (M1-21 and the tray are in flight)
- Safety settings, approval or permission code paths (CLAUDE.md rules 1-6)
- services/api/src/{jobs,fleet,policy}/**
- services/workers/**

## Implements
- `projects.md` (new, written by P1-01)
- [mcp-tools](../specs/mcp-tools.md)
- [0033-saved-projects-and-detected-printer-profiles](../decisions/0033-saved-projects-and-detected-printer-profiles.md)
- [roadmap › P1 — Photos → CAD (in parallel with M1; ADR-0031, ADR-0032)](../roadmap.md)

## Decisions it follows
- [ADR-0028](../decisions/0028-local-only-single-install-no-accounts.md)
- [ADR-0033](../decisions/0033-saved-projects-and-detected-printer-profiles.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `project_folder_matches_manifest`
- [ ] `index_rebuilds_from_folders`
- [ ] `export_then_import_round_trips`
- [ ] `import_refuses_paths_outside_the_project` (zip slip)
- [ ] `agent_cannot_delete_a_project_or_a_persons_note`
- [ ] `notes_record_author_and_time`
- [ ] `just check`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- projects.md if needed
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`projects`
