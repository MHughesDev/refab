# M2-06 · Auto-approve: the standing decision, the 7-day acknowledgment, standing tokens and the bridge's own checks

**Milestone:** M2 · **Status:** planned · **Depends on:** M2-01 (the contract: ADR-0047, safety-policy.md "Approval modes", jobs-api.md "Auto-approve (M2)", bridge-hub-protocol.md "Auto-approve at the bridge (M2)")

## Goal
Build auto-approve exactly as ADR-0047 and the M2 sections of the specs say, in the server **and** again in the bridge's gate (CLAUDE.md rules 1-3, 6):
- The policy's standing decision: a start needs no person only when every condition in safety-policy.md "Approval modes" holds (mode `auto_approve` set by a person, the tray tick `Allow auto-approve` for that printer, a current 7-day standing bed-clear acknowledgment, the agent on the list, the limits: allowed hours, max print time with a known estimate, temperatures, material, `auto_approve.max_jobs_per_day` over a rolling 24 h). Otherwise `needs_human` with the reason.
- The acknowledgment: its exact text, a person's tick only (phone or window, human-only), 7 days, renewed with one tap.
- What ends auto-approve (mode back to `always_ask`, event `auto_approve.off` with the reason): fault, printer error, a failed or cancelled job after it started, Stop, the kill switch, a connection change or identity check, the 7 days running out, removal, the person turning it off. A completed print does not end it.
- Standing tokens: minted only at idle, after the policy is checked again (falling back to asking if it no longer holds), one job, one printer, at most 120 s.
- The gate (layer 2) checks on its own: the acknowledgment matches the synced one, is under 7 days old and newer than the bridge's own last-interruption record (`interrupted_at`, reported in `printer.local_settings`); the agent is synced; the lifetime; the daily count; then idle, caps and the G-code scan as for every start. A person's own job under auto-approve keeps a human token and its per-print bed-clear.
- Resume after a fault always needs a person (ADR-0023).
- Remove `auto_approve_not_available`; the tray tick goes live (tray only, a click, never from an agent or the web view); the `approval_mode` SettingsCard and per-printer settings on the phone and in the window (app-ui.md, desktop-app.md "Per-printer settings (M2)"); all human-only.
- Move `auto_approve.max_jobs_per_day` from configuration.md "Keys M2 adds" into the class tables together with the field in refab-config.

## Owns (may create and change)
- services/api/crates/policy/**, services/api/src/jobs/** (the mint path and the events), services/api/src/config/** (the keys), packages/config-schema/**
- apps/bridge/crates/gate/**, apps/bridge/crates/core/** (only the interruption record and `interrupted_at` in local settings; M2-04 will also touch core for drivers: keep your change small and in its own module)
- packages/protocol/** (only `interrupted_at` and anything the token check needs; run `just schema`)
- apps/mobile/src/** (the approval mode and acknowledgment UI), apps/bridge/ui/**, apps/bridge/src-tauri/** (the tick), packages/client/**
- The M2 auto-approve parts of docs/specs (as built), configuration.md's class tables for the new key

## Must not touch
- Routing (M2-05) and network printers (M2-04)
- Accepted ADRs (supersede only)
- No agent path may set the mode, the acknowledgment, the tick or the daily limit (rule 6). Human-only lists stay in sync if you add a human-only card or function (`human_only_lists_match_the_app_catalog`).

## Done when (proof)
Every server and bridge test named in safety-policy.md "Required test cases" for auto-approve, at least:
- [ ] server: `auto_approve_needs_mode_ack_and_tick`, `auto_approve_agent_not_on_list_needs_human`, `auto_approve_daily_limit_needs_human`, `auto_approve_unknown_estimate_needs_human`, `auto_approve_ack_lasts_seven_days`, `auto_approve_ended_by_fault_pause`, `auto_approve_ended_by_cancel_of_started_job`, `auto_approve_ended_by_failed_job`, `auto_approve_ended_by_stop_printer`, `auto_approve_ended_by_connection_change`, `auto_approve_ended_by_bridge_interruption_report`, `completed_print_keeps_auto_approve`, `standing_token_minted_only_at_idle_for_one_job`, `standing_recheck_at_mint_falls_back_to_asking`, `person_job_under_auto_approve_still_confirms_bed_clear`, `agent_cannot_write_ack_or_daily_limit`
- [ ] bridge: `standing_token_ack_not_synced_rejected`, `standing_token_ack_older_than_seven_days_rejected`, `standing_token_ack_before_last_interruption_rejected`, `standing_token_agent_not_synced_rejected`, `standing_token_lifetime_over_120s_rejected`, `standing_token_daily_limit_rejected`, `interruption_reported_in_local_settings`, `human_token_unaffected_by_auto_approve_checks`
- [ ] window: `allow_auto_approve_tick_needs_a_click`, `auto_approve_ack_needs_its_own_tick`; phone tests for the acknowledgment and the mode
- [ ] An e2e test in tests/e2e: an agent's job under auto-approve starts with no person on the fake Marlin printer; after a Stop it needs a person again
- [ ] `just check` passes; no new warnings
