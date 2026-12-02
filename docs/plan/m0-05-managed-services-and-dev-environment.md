# M0-05 · Managed services and dev environment

**Milestone:** M0 · **Status:** planned · **Depends on:** [M0-01](m0-01-monorepo-scaffolding.md)

## Goal
Record the hosting, Postgres, object storage, identity and secrets choices, and give every developer and agent a local stack: Postgres in Docker, local-filesystem object storage, a dev identity issuer and env-based secrets, all behind the same interfaces production uses.

## Owns (may create and change)
- docs/decisions (new records only)
- docker-compose.yml
- .env.example
- docs/plan/owner-setup.md
- justfile (dev recipes)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- Any crate source

## Implements
- [architecture › 5. Deployment (v1)](../architecture.md)
- [licensing › Planned dependencies](../licensing.md)

## Decisions it follows
- [ADR-0008](../decisions/0008-managed-identity-with-oauth21-for-mcp.md)
- [ADR-0009](../decisions/0009-shared-database-tenant-isolation.md)
- [ADR-0025](../decisions/0025-hosting-and-managed-services.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `docker compose up -d db` then `just db-check` connects to Postgres 16
- [ ] owner-setup.md lists each account the owner must create, with the exact steps and what to send back
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- ADR-0025 status moves from Proposed to Accepted when the owner confirms the accounts
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`postgres`, `object-store`, `secrets-manager`

## Notes
- Needs the owner: cloud host, managed Postgres, R2, identity provider and Anthropic API sign-ups (money and accounts).
