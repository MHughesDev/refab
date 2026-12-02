# M1-07 · API foundation: accounts, fleet, settings, files, tenancy

**Milestone:** M1 · **Status:** planned · **Depends on:** [M0-03](m0-03-packages-protocol-v0-types-token-schema.md), [M0-04](m0-04-packages-config-schema-v0-fields-owners.md), [M0-05](m0-05-managed-services-and-dev-environment.md)

## Goal
The cloud service skeleton: axum, Postgres with migrations, row-level security on account_id, sign-in through the identity provider (dev issuer locally), accounts, devices, printers and shadow state, settings with ownership and versions, presigned file URLs, the activity log, and log redaction.

## Owns (may create and change)
- services/api/** except crates/policy, src/hub, src/jobs, src/approvals

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- services/api/crates/policy
- apps/**

## Implements
- [architecture › Responsibilities](../architecture.md)
- [configuration › Configuration model (draft v0)](../specs/configuration.md)
- [0009-shared-database-tenant-isolation](../decisions/0009-shared-database-tenant-isolation.md)

## Decisions it follows
- [ADR-0001](../decisions/0001-modular-monolith-with-workers-and-edge-bridge.md)
- [ADR-0008](../decisions/0008-managed-identity-with-oauth21-for-mcp.md)
- [ADR-0009](../decisions/0009-shared-database-tenant-isolation.md)
- [ADR-0010](../decisions/0010-layered-versioned-configuration.md)
- [ADR-0012](../decisions/0012-mcp-as-thin-layer.md)
- [ADR-0018](../decisions/0018-crate-layout-and-module-boundaries.md)
- [ADR-0021](../decisions/0021-agent-first-app-with-shared-tool-layer.md)
- [ADR-0025](../decisions/0025-hosting-and-managed-services.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] Against Postgres (CI service container): `rls_blocks_cross_account_{select,insert,update,delete}` for every table, table-driven
- [ ] `every_table_has_account_id` (schema introspection test)
- [ ] `unauthenticated_rejected`; `expired_token_rejected`
- [ ] `settings_patch_by_user_ok`; `settings_patch_user_field_by_agent_refused`; `settings_versions_record_actor`
- [ ] `human_only_endpoints_refuse_agent_credentials` (approve, bed-clear, cancel, stop, kill switch, settings, secrets)
- [ ] `assistant_grant_created_per_account_with_default_scopes`
- [ ] `printer_access_code_relayed_once_never_stored_or_logged`
- [ ] `presigned_upload_and_download`
- [ ] `activity_log_written_for_each_action`
- [ ] `logs_redact_secrets`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`rest-api`, `accounts`, `fleet`, `files`, `activity-log`, `config-resolver`, `cfg-versions`, `cfg-sync`
