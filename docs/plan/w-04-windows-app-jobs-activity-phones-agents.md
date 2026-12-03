# W-04 · Windows app: Jobs, Activity, Phones & agents, Settings

**Milestone:** W · **Status:** planned · **Depends on:** [W-03](w-03-windows-app-shell-home-printers-and.md), [M1-30](m1-30-server-model-providers-openai-compatible-none.md)

## Goal
The rest of `desktop-app.md`: Jobs (filters, search, table, detail panel with the timeline; `Print a file` and `Print again`, which create the job and ask for approval, never approve); Activity (needs a read route: spec it first in `jobs-api.md`, add `GET /v1/activity` to the server, person and tray only, no secrets); Phones & agents (moved from M1-06, plus, for each grant, the ready-made set-up for Claude Code (`claude mcp add`), Claude Desktop (its JSON block) and other MCP clients, ADR-0038); Settings (General, Assistant (provider, address, model, key and `Check connection`, ADR-0038), Printers & safety, Slicer, Scanning, Data with back-up and restore, Diagnostics with the support bundle, About). Back-up and restore need server support: spec them first (`desktop-app.md` and a new section in `jobs-api.md` or `configuration.md`), then build them in the server.

## Owns (may create and change)
- apps/bridge/ui/** (these pages)
- apps/bridge/src-tauri/src/** (their commands)
- services/api/src/activity/** and the one route block in services/api/src/http/** (the activity reader)
- services/api/src/backup/** (new) and its route block
- docs/specs/jobs-api.md (Activity; Back-up and restore)
- docs/specs/desktop-app.md (as built)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- Safety settings, approval or permission code paths in the server or the bridge gate (CLAUDE.md rules 1-6)
- apps/mobile/**
- apps/bridge/crates/**
- services/api/src/{jobs,policy,tools,assistant}/**

## Implements
- [desktop-app](../specs/desktop-app.md)
- [jobs-api](../specs/jobs-api.md)
- [safety-policy](../specs/safety-policy.md)
- [configuration](../specs/configuration.md)
- [app-socket](../specs/app-socket.md)

## Decisions it follows
- [ADR-0028](../decisions/0028-local-only-single-install-no-accounts.md)
- [ADR-0035](../decisions/0035-windows-app-is-the-full-control-centre.md)
- [ADR-0038](../decisions/0038-choose-the-assistant-model-provider.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `print_a_file_creates_job_and_waits_for_approval` (no code path approves)
- [ ] `print_again_uses_same_file_and_printer`
- [ ] `activity_route_is_person_only_and_has_no_secrets`
- [ ] `backup_refused_while_delivering`
- [ ] `restore_refused_unless_every_printer_idle`
- [ ] `support_bundle_has_no_secrets`
- [ ] `phones_and_grants_tray_only`
- [ ] `agent_setup_text_shows_token_only_once`
- [ ] `assistant_provider_change_needs_a_click`
- [ ] `just check`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- desktop-app.md
- jobs-api.md
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`win-jobs`, `win-connections`, `win-settings`
