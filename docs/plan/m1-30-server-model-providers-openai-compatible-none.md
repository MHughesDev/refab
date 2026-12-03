# M1-30 · Server: model providers (OpenAI-compatible, none) and Check connection

**Milestone:** M1 · **Status:** planned · **Depends on:** [M1-29](m1-29-specs-choosing-the-assistant-s-model.md)

## Goal
Build M1-29 in the server: the provider setting (person-only, logged); an OpenAI-compatible `Model` beside the Claude one, behind the existing trait, translating requests, tool calls, tool results, errors and usage; the address rules checked on every connection (resolve, then refuse a public address over http), no redirects; the optional `openai-compatible-api-key` bound to its origin, so a changed base URL never receives the old key; `none` makes no model request and reports `turned_off`; `Check connection`; usage estimates when a provider reports none.

## Owns (may create and change)
- services/api/src/assistant/** (the adapter, the setting, the check)
- services/api/src/http/** (the Assistant settings and check route blocks only)
- services/api/src/secrets/** (the second secret and its origin binding only)
- services/api/migrations/** (only new files, if the settings need them)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- apps/**
- services/api/crates/policy/** beyond adding the new keys' class
- services/api/src/tools/**

## Implements
- [app-socket](../specs/app-socket.md)
- [configuration](../specs/configuration.md)
- [safety-policy](../specs/safety-policy.md)

## Decisions it follows
- [ADR-0005](../decisions/0005-three-layer-safety-enforcement.md)
- [ADR-0021](../decisions/0021-agent-first-app-with-shared-tool-layer.md)
- [ADR-0028](../decisions/0028-local-only-single-install-no-accounts.md)
- [ADR-0038](../decisions/0038-choose-the-assistant-model-provider.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `openai_compatible_maps_tools_and_results` (recorded responses from Ollama, LM Studio, vLLM and an OpenAI-style cloud)
- [ ] `key_never_sent_to_a_changed_origin`
- [ ] `http_only_for_loopback_or_private_addresses` (including a name that resolves to a public address)
- [ ] `no_redirect_followed`
- [ ] `provider_settings_are_person_only` (an agent gets `human_only`)
- [ ] `none_makes_no_model_request`
- [ ] `check_connection_reports_no_tool_calls`
- [ ] `usage_estimated_when_not_reported`
- [ ] `key_never_in_logs_or_requests` (captured logs and recorded bodies)
- [ ] `just check`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- the specs if the build shows a gap
- (no architecture parts)

## Notes
- Safety must not depend on the model: the tests run the same agent-cannot-approve and agent-cannot-change-safety e2e checks with the OpenAI-compatible fake.
