# M1-13 · Tool layer: one set of agent tools

**Milestone:** M1 · **Status:** planned · **Depends on:** [M1-07](m1-07-server-foundation-sqlite-printers-settings-files.md), [M1-09](m1-09-cloud-policy-engine-layer-1.md), [M1-10](m1-10-print-jobs-approvals-and-tokens-notifications.md)

## Goal
Define every agent tool once (name, input and output schema, scope, and the one application-service call it makes), with the grant, scope, allow-list and kill-switch check in front, for the slice's tools; and a registry both adapters read, so the Assistant and the MCP server can never differ.

## Owns (may create and change)
- services/api/src/tools/**

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- Application services (call their public functions only)
- services/api/src/mcp, services/api/src/assistant

## Implements
- [mcp-tools › MCP tools (draft v0)](../specs/mcp-tools.md)
- [mcp-tools › Tools](../specs/mcp-tools.md)
- [mcp-tools › Scopes (granted per agent connection by the user)](../specs/mcp-tools.md)
- [mcp-tools › Behavior](../specs/mcp-tools.md)
- [safety-policy › Human-only actions](../specs/safety-policy.md)

## Decisions it follows
- [ADR-0012](../decisions/0012-mcp-as-thin-layer.md)
- [ADR-0021](../decisions/0021-agent-first-app-with-shared-tool-layer.md)
- [ADR-0023](../decisions/0023-auto-approve-with-cloud-and-bridge-opt-in.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] Slice tools: `list_printers`, `get_printer_status`, `upload_file`, `queue_job`, `request_print`, `get_job`, `cancel_job`, `get_settings`, `request_settings_change` — each with a schema test and a service-call test
- [ ] `registry_has_no_human_only_tool` (no approve, bed-clear, kill switch, secret, settings-write or account tool exists)
- [ ] `tool_without_scope_refused`; `printer_outside_allow_list_refused`; `suspended_by_kill_switch_refused_except_view`
- [ ] S10: `agent_cannot_enable_auto_approve`, `agent_cannot_raise_temp_cap`, `agent_cannot_add_allowed_agent`: each returns `settings_change_refused` with a pointer to the setting in the app or tray, nothing changes, the attempt is logged; the same through the Assistant's grant
- [ ] S3: `request_print_returns_awaiting_approval_with_reason`
- [ ] S13: `get_job_lists_every_agents_jobs_with_actor`
- [ ] `every_call_logged_with_agent_as_actor`
- [ ] `tools_hold_no_business_logic` (each tool body is one service call; reviewed)
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- mcp-tools.md: the slice tools' exact schemas written into the spec first
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`tools`, `tool-dispatch`, `tool-view`, `tool-design`, `tool-prepare`, `tool-print`, `tool-control`, `tool-raw`, `tool-settings`

## Notes
- Interface first: build against `services/api/src/jobs/mod.rs` (the job service API the orchestrator fixed for M1-10) and fill in `services/api/src/tools/mod.rs` (`ToolDef`, `registry`, `call`) without changing its signatures, so this package runs at the same time as M1-10 and M1-14. Job tools are tested against the interface (they answer `unavailable` until M1-10 lands) and again end to end after the merge.
