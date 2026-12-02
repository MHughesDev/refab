# M1-15 · A2UI React Native renderer and Refab catalog

**Milestone:** M1 · **Status:** planned · **Depends on:** [M0-01](m0-01-monorepo-scaffolding.md)

## Goal
A React Native renderer for A2UI v1.0 (message handling, data model, basic catalog) that passes the A2UI conformance suite, and the Refab catalog: agent cards (printer picker, slice summary, progress with Cancel pinned) and the human-only card components whose functions are `rendererOnly` and need user activation.

## Owns (may create and change)
- apps/mobile/src/a2ui/**

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- The rest of apps/mobile (M1-11)

## Implements
- [product-overview › Agent-first (ADR-0021)](../product-overview.md)
- [safety-policy › Human-only actions](../specs/safety-policy.md)

## Decisions it follows
- [ADR-0014](../decisions/0014-languages-rust-core-python-workers-typescript-ui.md)
- [ADR-0022](../decisions/0022-a2ui-for-agent-rendered-cards.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] A2UI v1.0 conformance suite passes (fixtures from github.com/google/A2UI, Apache-2.0, kept with their licence notice)
- [ ] `unknown_component_rejected`; `component_outside_catalogs_rejected`
- [ ] `renderer_only_function_never_triggered_by_agent_message`
- [ ] `human_only_actions_require_user_activation`
- [ ] `agent_card_action_sends_event_to_agent`
- [ ] `data_model_updates_rerender`
- [ ] Reuses A2UI TypeScript core packages only where licence and React Native allow; each listed with its licence
- [ ] npm licence check passes
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`app-a2ui`, `app-cards`
