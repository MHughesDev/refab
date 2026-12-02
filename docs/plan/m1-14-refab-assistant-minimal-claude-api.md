# M1-14 · Refab Assistant (minimal, Claude API)

**Milestone:** M1 · **Status:** planned · **Depends on:** [M1-13](m1-13-tool-layer-one-set-of-agent.md), [M0-03](m0-03-packages-protocol-v0-types-token-schema.md)

## Goal
The in-app agent: conversations on this install, an agent loop that sends the conversation and the tool-layer definitions to the model and runs the tool calls it asks for under the install's Assistant grant, a card builder that turns results into A2UI v1.0 messages from the Refab catalog (human-only cards by ID only), and a usage meter with a monthly cap.

## Owns (may create and change)
- services/api/src/assistant/**
- services/api/migrations (assistant tables only)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- services/api/src/tools (ask for new tools)
- apps/**

## Implements
- [mcp-tools › MCP tools (draft v0)](../specs/mcp-tools.md)
- [configuration › Assistant](../specs/configuration.md)
- [safety-policy › Human-only actions](../specs/safety-policy.md)
- [product-overview › Agent-first (ADR-0021)](../product-overview.md)

## Decisions it follows
- [ADR-0021](../decisions/0021-agent-first-app-with-shared-tool-layer.md)
- [ADR-0022](../decisions/0022-a2ui-for-agent-rendered-cards.md)
- [ADR-0023](../decisions/0023-auto-approve-with-cloud-and-bridge-opt-in.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] All tests use a scripted fake model behind a `Model` trait; no network in CI
- [ ] `assistant_tools_equal_registry` (it is handed exactly the tool layer's definitions)
- [ ] `assistant_acts_under_its_grant`; `assistant_suspended_by_kill_switch`
- [ ] `secret_never_in_model_context` (a secure-input value never appears in any model request)
- [ ] `human_only_cards_carry_ids_only` (approval, secure input, settings and stop surfaces carry no agent-set values)
- [ ] `a2ui_messages_validate_against_v1_0_schema`
- [ ] `usage_shown_and_capped_per_month`
- [ ] `long_conversation_summarised_under_budget`
- [ ] `model_down_returns_degraded_notice`
- [ ] `api_key_never_logged`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- configuration.md › Assistant: retention and cap defaults pinned down if unclear
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`assistant`, `as-chat`, `as-loop`, `as-a2ui`, `as-meter`

## Notes
- Interface first: read only `tools::registry()` and call only `tools::call()` (`services/api/src/tools/mod.rs`, fixed by the orchestrator), so this package runs at the same time as M1-13; tests use a fake registry behind the same types.
- The model API key is the user's own, entered once in a secure input and held with DPAPI (ADR-0028); the owner needs a key for development and CI uses a scripted fake model.
