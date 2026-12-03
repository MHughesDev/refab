# P1-11 · App: capture and 3D preview cards

**Milestone:** P1 · **Status:** planned · **Depends on:** [P1-01](p1-01-photos-cad-specs.md), [M1-24](m1-24-app-design-pass-minimal-and-intuitive.md)

## Goal
The capture card (guided photos with the scale card in view, sent to the PC) and the 3D preview card (the GLB, key dimensions, ask for changes), plus any human-only design approval `app-socket.md` defines.

## Owns (may create and change)
- apps/mobile/src/a2ui/** (the new cards; catalog lines)
- apps/mobile/src/capture/** (new)
- apps/mobile/package.json (camera and 3D dependencies, allowed licences)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- apps/mobile/** and apps/bridge/** unless listed (M1-21 and the tray are in flight)
- Safety settings, approval or permission code paths (CLAUDE.md rules 1-6)
- apps/mobile/src/ui/** and src/status/** (M1-21)
- services/**

## Implements
- [app-socket › Cards](../specs/app-socket.md)
- `photos-to-cad.md` (new, written by P1-01)
- [roadmap › P1 — Photos → CAD (in parallel with M1; ADR-0031, ADR-0032)](../roadmap.md)

## Decisions it follows
- [ADR-0022](../decisions/0022-a2ui-for-agent-rendered-cards.md)
- [ADR-0029](../decisions/0029-chat-first-app-with-a-minimal-ui.md)
- [ADR-0031](../decisions/0031-photos-to-cad-is-core-on-the-pc.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] card tests with fixtures for each state
- [ ] photos upload over the paired connection only
- [ ] no human-only action without the person's tap
- [ ] `just check` and `just licenses`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- app-socket.md if needed
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`app-capture`, `app-review`
