# M1-16 · Phone pairing, LAN listener and agent credentials

**Milestone:** M1 · **Status:** planned · **Depends on:** [M1-07](m1-07-server-foundation-sqlite-printers-settings-files.md)

## Goal
How anything reaches the server on the PC (ADR-0028): HTTPS on the private local network with the server's own certificate (key in DPAPI), never on a public interface; phone pairing by a QR code from the tray (LAN address, one-time code valid 10 minutes, certificate fingerprint) that yields a device credential; listing and removing paired phones; agent grant tokens created in the tray, stored hashed and shown once; and the verifier that turns each credential into a person (phone or tray) or an agent grant.

## Owns (may create and change)
- services/api/src/pairing/**
- services/api/src/listen/**
- services/api/src/auth/** (replacing the OIDC verifier)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- apps/**
- services/api/crates/policy

## Implements
- [safety-policy › Human-only actions](../specs/safety-policy.md)
- [mcp-tools › Scopes (granted per agent connection by the user)](../specs/mcp-tools.md)

## Decisions it follows
- [ADR-0021](../decisions/0021-agent-first-app-with-shared-tool-layer.md)
- [ADR-0028](../decisions/0028-local-only-single-install-no-accounts.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `qr_code_single_use_and_expires_in_10_min`
- [ ] `certificate_fingerprint_matches_qr`
- [ ] `removed_phone_refused_at_once`
- [ ] `listener_refuses_public_interfaces`
- [ ] `agent_token_shown_once_stored_hashed`
- [ ] `revoked_agent_token_refused`
- [ ] `phone_credential_is_a_person_agent_token_is_not`
- [ ] `pairing_code_never_logged`
- [ ] `just check` passes; no new warnings
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`pairing-phones`
