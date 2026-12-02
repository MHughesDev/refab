# M0-03 · packages/protocol v0: types, token, schema, TypeScript, Python

**Milestone:** M0 · **Status:** planned · **Depends on:** [M0-01](m0-01-monorepo-scaffolding.md)

## Goal
Define every v0 message of the bridge ↔ hub protocol and the approval token in Rust, with sign and verify, and export JSON Schema, TypeScript and pydantic models from it.

## Owns (may create and change)
- packages/protocol/**
- packages/protocol/ts/**
- services/workers/src/refab_workers/protocol/** (generated)
- docs/specs/bridge-hub-protocol.md (payload tables)
- justfile (schema recipe)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- Any other crate

## Implements
- [bridge-hub-protocol › Envelope](../specs/bridge-hub-protocol.md)
- [bridge-hub-protocol › Delivery rules (ADR-0003)](../specs/bridge-hub-protocol.md)
- [bridge-hub-protocol › Connection lifecycle](../specs/bridge-hub-protocol.md)
- [bridge-hub-protocol › Message types (v0)](../specs/bridge-hub-protocol.md)
- [bridge-hub-protocol › Versioning](../specs/bridge-hub-protocol.md)
- [safety-policy › Cloud policy (layer 1)](../specs/safety-policy.md)

## Decisions it follows
- [ADR-0003](../decisions/0003-commands-expire-and-are-idempotent.md)
- [ADR-0014](../decisions/0014-languages-rust-core-python-workers-typescript-ui.md)
- [ADR-0015](../decisions/0015-cloud-signed-approval-tokens-minted-at-start.md)
- [ADR-0016](../decisions/0016-command-lifetime-bounds-and-persistent-dedupe.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `envelope_roundtrip` for every message type (proptest-generated values; serde JSON round trip is identity)
- [ ] `unknown_fields_are_ignored` and `missing_required_field_fails` per message family
- [ ] `command_lifetime_bound`: helper reports lifetime; constant MAX_COMMAND_LIFETIME = 600 s; DEFAULT = 60 s
- [ ] `ack_statuses_complete`: accepted, expired, duplicate, rejected{reason} with reasons including lifetime_too_long and clock_skew
- [ ] `token_sign_verify_ok`; `token_tampered_<field>_fails` for every bound claim; `token_wrong_key_fails`; `token_life_over_10_min_refused_at_mint`
- [ ] `token_canonical_encoding_vectors`: fixed vectors in tests/vectors/token.json produce identical bytes and signatures
- [ ] `just schema` writes packages/protocol/schema/*.json, packages/protocol/ts/src/generated.ts and the Python models; `tsc --noEmit` and `python -c "import refab_workers.protocol"` pass; re-running produces no diff
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- bridge-hub-protocol.md: a payload table for each message type, written before the code (spec first)
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`protocol`, `proto-types`, `proto-token`, `proto-schema`, `proto-ts`, `proto-py`
