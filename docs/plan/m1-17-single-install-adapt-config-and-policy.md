# M1-17 · Single install: adapt config and policy (no accounts)

**Milestone:** M1 · **Status:** planned · **Depends on:** [M0-04](m0-04-packages-config-schema-v0-fields-owners.md), [M1-09](m1-09-cloud-policy-engine-layer-1.md)

## Goal
Adapt the built crates to ADR-0028: the configuration's account layer becomes the install layer and removed fields go; the policy's "authenticated actor" check becomes a person (tray or paired phone) or a grant of this install; the token keeps its `account_id` claim as a fixed install ID so the encoding and test vectors do not change. No safety rule changes.

## Owns (may create and change)
- packages/config-schema/**
- services/api/crates/policy/**
- packages/protocol (docs and the install-ID constant only)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- apps/**
- services/api/src/**

## Implements
- [configuration › Configuration model (draft v0)](../specs/configuration.md)
- [safety-policy › Action classes](../specs/safety-policy.md)
- [safety-policy › Required test cases](../specs/safety-policy.md)

## Decisions it follows
- [ADR-0010](../decisions/0010-layered-versioned-configuration.md)
- [ADR-0028](../decisions/0028-local-only-single-install-no-accounts.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] Every existing test in refab-config and refab-policy still passes, renamed where it named accounts
- [ ] `install_layer_replaces_account_layer`
- [ ] `removed_fields_rejected`
- [ ] `person_or_grant_of_this_install_only`
- [ ] `token_vectors_unchanged`
- [ ] `local_fields_match_protocol`
- [ ] `just schema` shows no drift after regeneration
- [ ] `just check` passes
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- configuration.md and safety-policy.md already rewritten for ADR-0028; follow them
- (no architecture parts)
