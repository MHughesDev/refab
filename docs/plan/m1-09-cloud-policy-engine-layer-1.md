# M1-09 · Cloud policy engine (layer 1)

**Milestone:** M1 · **Status:** planned · **Depends on:** [M0-03](m0-03-packages-protocol-v0-types-token-schema.md), [M0-04](m0-04-packages-config-schema-v0-fields-owners.md)

## Goal
The pure policy crate: given an actor, an action, a printer and the resolved settings at `now`, decide allow, needs_human(reason) or refuse(reason), running the checks in the spec order, including the approval mode. Used by every tool call and every human action.

## Owns (may create and change)
- services/api/crates/policy/**

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- services/api/src/**

## Implements
- [safety-policy › Action classes](../specs/safety-policy.md)
- [safety-policy › Approval modes](../specs/safety-policy.md)
- [safety-policy › Cloud policy (layer 1)](../specs/safety-policy.md)
- [safety-policy › Agent-specific protections](../specs/safety-policy.md)
- [safety-policy › Required test cases](../specs/safety-policy.md)
- [configuration › Agent grants](../specs/configuration.md)

## Decisions it follows
- [ADR-0005](../decisions/0005-three-layer-safety-enforcement.md)
- [ADR-0010](../decisions/0010-layered-versioned-configuration.md)
- [ADR-0012](../decisions/0012-mcp-as-thin-layer.md)
- [ADR-0015](../decisions/0015-cloud-signed-approval-tokens-minted-at-start.md)
- [ADR-0018](../decisions/0018-crate-layout-and-module-boundaries.md)
- [ADR-0021](../decisions/0021-agent-first-app-with-shared-tool-layer.md)
- [ADR-0023](../decisions/0023-auto-approve-with-cloud-and-bridge-opt-in.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] One test per check, in order, and `first_failing_check_is_reported`
- [ ] Defaults per action class: observe/prepare allowed for scopes; start needs a human under always_ask; control allowed; resume after a fault always needs a human; heat/move needs idle-or-paused and caps; raw G-code off
- [ ] S3: `auto_approve_bed_temp_over_limit_needs_human` (names the limit; no token), `auto_approve_outside_allowed_hours_needs_human`, `auto_approve_material_not_allowed_needs_human`, `auto_approve_duration_over_limit_needs_human`, `auto_approve_agent_not_allowed_needs_human`, `auto_approve_inside_limits_allows_standing`
- [ ] S8: `fault_resume_never_auto_approved`
- [ ] S13: `auto_approve_checked_per_agent`
- [ ] `agent_never_changes_safety_settings_approval_mode_or_grants`; the Assistant is an ordinary agent: `assistant_grant_same_rules_as_mcp_agent`
- [ ] `suspended_grant_refused_except_view`
- [ ] `quiet_hours_block_start`
- [ ] proptest: no agent request without the print scope ever yields allow for a start; under always_ask no agent request ever yields allow for a start
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`policy-engine`, `pol-actor`, `pol-scopes`, `pol-allowlist`, `pol-schedule`, `pol-fit`, `pol-rule`, `pol-decision`
