# M0-04 · packages/config-schema v0: fields, owners, resolver

**Milestone:** M0 · **Status:** planned · **Depends on:** [M0-01](m0-01-monorepo-scaffolding.md), [M0-03](m0-03-packages-protocol-v0-types-token-schema.md)

## Goal
Encode the configuration model as typed fields with owners and defaults, a resolver that merges account → location → bridge → printer → job, and the ownership rule that agents cannot change user fields.

## Owns (may create and change)
- packages/config-schema/**
- docs/specs/configuration.md (clarifications only)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- Any other crate

## Implements
- [configuration › Configuration model (draft v0)](../specs/configuration.md)
- [configuration › Account](../specs/configuration.md)
- [configuration › Bridge (control device)](../specs/configuration.md)
- [configuration › Printer](../specs/configuration.md)
- [configuration › Job](../specs/configuration.md)
- [configuration › Agent grants](../specs/configuration.md)
- [safety-policy › Approval modes](../specs/safety-policy.md)

## Decisions it follows
- [ADR-0005](../decisions/0005-three-layer-safety-enforcement.md)
- [ADR-0010](../decisions/0010-layered-versioned-configuration.md)
- [ADR-0016](../decisions/0016-command-lifetime-bounds-and-persistent-dedupe.md)
- [ADR-0023](../decisions/0023-auto-approve-with-cloud-and-bridge-opt-in.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `defaults_match_spec`: a table copied from the spec asserts every default (approval mode `always_ask`, `allow_auto_approve` off)
- [ ] `approval_mode_and_limits_are_user_owned`; `auto_approve_limits_never_above_temp_caps`; `turning_on_auto_approve_requires_ack`; `turning_off_clears_ack`
- [ ] `local_fields_never_in_config_sync`: `allow_auto_approve` (owner `local`) cannot be set by the user, an agent or the cloud resolver
- [ ] `calibration_fit_is_agent_bounded_0_to_1_mm`
- [ ] `agent_cannot_change_user_field`: table-driven over every user-owned field (all safety and permission fields)
- [ ] `agent_bounded_within_limits` and `agent_bounded_outside_limits_refused`
- [ ] `detected_and_system_fields_refuse_user_and_agent`
- [ ] `job_layer_cannot_override_safety`
- [ ] `resolver_precedence` (later layer wins; unset inherits) with proptest over random layer stacks
- [ ] `command_expiry_clamped_to_10_min`
- [ ] JSON Schema of the settings exported for the app; drift-checked by `just schema`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- configuration.md: any field whose type or range was unclear is pinned down in the spec in the same change
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`config-schema`, `cfg-account`, `cfg-location`, `cfg-bridge`, `cfg-printer`, `cfg-job`, `cfg-ownership`, `cfg-resolve`
