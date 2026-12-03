# W-02 · packages/client: one API client, status words and tokens for both apps

**Milestone:** W · **Status:** planned · **Depends on:** [M1-24](m1-24-app-design-pass-minimal-and-intuitive.md)

## Goal
Move the phone's typed API client, the frame's status and wording logic (status words, active printers, what Stop does, the approval list) and the design tokens out of `apps/mobile` into a new TypeScript package `packages/client`, platform-neutral (no React Native imports; fetch and the credential are injected), and make the phone use it with no behaviour change. The Windows window uses it next (W-03).

## Owns (may create and change)
- packages/client/** (new)
- pnpm-workspace.yaml, root package.json (the new package)
- apps/mobile/src/api/**, apps/mobile/src/status/**, apps/mobile/src/theme/** (now re-exports or thin adapters)
- apps/mobile/package.json (the dependency)
- apps/mobile/test/** (moved tests)
- tools/check_boundaries.py (the package's allowed imports)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- Safety settings, approval or permission code paths in the server or the bridge gate (CLAUDE.md rules 1-6)
- apps/mobile/src/ui/** beyond import paths
- apps/mobile/src/a2ui/**
- services/**
- apps/bridge/**

## Implements
- [app-ui](../specs/app-ui.md)
- [desktop-app](../specs/desktop-app.md)

## Decisions it follows
- [ADR-0014](../decisions/0014-languages-rust-core-python-workers-typescript-ui.md)
- [ADR-0035](../decisions/0035-windows-app-is-the-full-control-centre.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `client_has_no_platform_imports` (boundary check)
- [ ] the moved tests pass in packages/client; every app test still passes unchanged
- [ ] `status_words_never_show_state_names`
- [ ] `just check`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- README layout section
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`client-pkg`
