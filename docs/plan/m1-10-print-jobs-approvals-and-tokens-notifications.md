# M1-10 · Print jobs, approvals and tokens, notifications

**Milestone:** M1 · **Status:** planned · **Depends on:** [M1-07](m1-07-server-foundation-sqlite-printers-settings-files.md), [M1-08](m1-08-device-hub.md), [M1-09](m1-09-cloud-policy-engine-layer-1.md)

## Goal
The print-job state machine for an uploaded G-code file, approval requests and decisions, the bed-clear request at start time, human token minting (and the human token for a fault resume), retry with a fresh command after a retryable rejection, the kill switch, notifications (in the app while it is open, and Windows notifications on the PC; no push), and the wiring to the hub dispatcher.

## Owns (may create and change)
- services/api/src/jobs/**
- services/api/src/approvals/**
- services/api/src/notifications/**
- services/api/src/kill_switch.rs
- services/api/migrations (their tables only)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- services/api/src/hub (call its public API)
- services/api/crates/policy

## Implements
- [job-lifecycle › Print job states](../specs/job-lifecycle.md)
- [job-lifecycle › Rules](../specs/job-lifecycle.md)
- [safety-policy › Server policy (layer 1)](../specs/safety-policy.md)
- [architecture › Agent starts a print](../architecture.md)

## Decisions it follows
- [ADR-0007](../decisions/0007-job-lifecycle-state-machine-in-postgres.md)
- [ADR-0012](../decisions/0012-mcp-as-thin-layer.md)
- [ADR-0015](../decisions/0015-cloud-signed-approval-tokens-minted-at-start.md)
- [ADR-0016](../decisions/0016-command-lifetime-bounds-and-persistent-dedupe.md)
- [ADR-0023](../decisions/0023-auto-approve-with-cloud-and-bridge-opt-in.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] `illegal_transitions_refused` (table of every state × event)
- [ ] `every_transition_logged_with_actor`
- [ ] `start_never_sent_without_minted_token`
- [ ] `token_bound_to_device_printer_job_hash`; `token_life_at_most_10_min`
- [ ] `token_minted_only_when_delivered_and_idle`
- [ ] `bed_clear_requested_when_required`; `bed_clear_never_from_rule`; `approval_by_agent_refused`
- [ ] `not_delivered_never_retried`
- [ ] `cancel_from_every_active_state`
- [ ] `job_events_drive_state`
- [ ] S7: `rejected_not_idle_requeues_and_retries_with_fresh_command` (new ID, expiry and token; the old command never re-sent); `gcode_scan_rejection_fails_job_and_notifies`
- [ ] S8: `fault_pause_notifies_with_reason`; `fault_resume_requires_human_token`
- [ ] S9: `queued_jobs_get_fresh_commands_after_reconnect` and are re-checked against the current policy
- [ ] S11: `kill_switch_cancels_running_jobs`, `kill_switch_holds_queue`, `kill_switch_turns_off_auto_approve_everywhere_and_clears_ack`, `kill_switch_suspends_agent_write_scopes_keeps_view`, `after_kill_switch_agent_start_refused`
- [ ] S13: `one_job_per_printer_in_queue_order`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`jobs`, `jobs-machine`, `jobs-queue`, `jobs-retry`, `approvals`, `appr-request`, `appr-decision`, `appr-bedclear`, `appr-mint`, `appr-keys`, `notifications`, `kill-switch`

## Notes
- Interface first: `services/api/src/jobs/mod.rs` already holds the public job API (types and signatures fixed by the orchestrator so M1-13 and M1-14 can be built at the same time). Fill in the bodies; add to it freely, but change or remove nothing without the orchestrator.
- Standing tokens (auto-approve) are minted from M2; the state machine and token type allow them now.
