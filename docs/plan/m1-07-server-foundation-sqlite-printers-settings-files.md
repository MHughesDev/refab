# M1-07 · Server foundation: SQLite, printers, settings, files, activity log

**Milestone:** M1 · **Status:** planned · **Depends on:** [M0-03](m0-03-packages-protocol-v0-types-token-schema.md), [M0-04](m0-04-packages-config-schema-v0-fields-owners.md)

## Goal
The server on the PC (ADR-0028): axum, SQLite with migrations (one data set per install, no accounts), printers and shadow state, settings with ownership, versions and revert, files in a local folder served to the bridge over loopback, the activity log, a DPAPI secret store behind the `SecretStore` trait, the human-only boundary (agent credentials never reach human-only endpoints), and log redaction. Continues from the WIP on `pkg/m1-07`: keep the generic parts, replace Postgres/RLS/OIDC.

## Owns (may create and change)
- services/api/** except crates/policy, src/hub, src/jobs, src/approvals, src/pairing
- .env.example, docker-compose.yml (remove what local-only made moot)
- .github/workflows/ci.yml (remove the postgres service it added)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- services/api/crates/policy
- apps/**

## Implements
- [architecture › Responsibilities](../architecture.md)
- [configuration › Configuration model (draft v0)](../specs/configuration.md)

## Decisions it follows
- [ADR-0001](../decisions/0001-modular-monolith-with-workers-and-edge-bridge.md)
- [ADR-0007](../decisions/0007-job-lifecycle-state-machine-in-postgres.md)
- [ADR-0010](../decisions/0010-layered-versioned-configuration.md)
- [ADR-0012](../decisions/0012-mcp-as-thin-layer.md)
- [ADR-0018](../decisions/0018-crate-layout-and-module-boundaries.md)
- [ADR-0021](../decisions/0021-agent-first-app-with-shared-tool-layer.md)
- [ADR-0028](../decisions/0028-local-only-single-install-no-accounts.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `binds_loopback_by_default`; `refuses_public_bind` (only loopback and private-network addresses)
- [ ] `unpaired_client_gets_nothing` (every route but pairing refuses a request without a phone or agent credential)
- [ ] `settings_patch_by_person_ok`; `settings_patch_user_field_by_agent_refused`; `settings_versions_record_actor`; `revert_never_restores_bed_clear_ack`
- [ ] `human_only_endpoints_refuse_agent_credentials` (approve, bed-clear, cancel, stop, kill switch, settings, secrets)
- [ ] `assistant_grant_created_at_install_with_default_scopes`
- [ ] `printer_access_code_relayed_once_never_stored_or_logged`
- [ ] `dpapi_secret_store_roundtrip` (Windows CI)
- [ ] `bridge_downloads_file_over_loopback_with_hash`
- [ ] `activity_log_written_for_each_action`
- [ ] `logs_redact_secrets`
- [ ] `migrations_idempotent_on_existing_db`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`rest-api`, `accounts`, `fleet`, `files`, `activity-log`, `config-resolver`, `cfg-versions`, `cfg-sync`, `postgres`, `object-store`
