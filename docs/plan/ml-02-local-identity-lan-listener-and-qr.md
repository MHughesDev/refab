# ML-02 · Local identity, LAN listener and QR join

**Milestone:** ML · **Status:** planned · **Depends on:** [M1-07](m1-07-api-foundation-accounts-fleet-settings-files.md), [M1-13](m1-13-tool-layer-one-set-of-agent.md)

## Goal
In local mode the server issues its own tokens behind the verifier trait, listens on the LAN only over HTTPS with its own certificate, and lets a phone join by a QR code (LAN address, one-time code, certificate fingerprint); MCP OAuth works against the local issuer for agents on the same PC.

## Owns (may create and change)
- services/api/src/auth/local/**
- services/api/src/listen/**

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- apps/**
- services/api/crates/policy

## Implements
- [architecture › Local server mode (ADR-0027)](../architecture.md)
- [mcp-tools › Scopes (granted per agent connection by the user)](../specs/mcp-tools.md)
- [safety-policy › Human-only actions](../specs/safety-policy.md)

## Decisions it follows
- [ADR-0021](../decisions/0021-agent-first-app-with-shared-tool-layer.md)
- [ADR-0024](../decisions/0024-rmcp-for-the-mcp-server.md)
- [ADR-0027](../decisions/0027-local-server-mode-on-the-control-pc.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `local_issuer_tokens_verify_and_expire`
- [ ] `qr_code_single_use_and_expires`
- [ ] `listener_refuses_public_bind`
- [ ] `human_only_endpoints_refuse_agent_tokens_in_local_mode`
- [ ] `mcp_oauth_against_local_issuer`
- [ ] `certificate_fingerprint_matches_qr`
- [ ] `just check` passes; no new warnings
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`lm-identity`, `lm-lan`
