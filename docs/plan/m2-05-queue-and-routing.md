# M2-05 · The queue with routing: best available printer, approvals bound to a printer and its G-code, re-routing

**Milestone:** M2 · **Status:** planned · **Depends on:** M2-01 (ADR-0046, job-lifecycle.md "Routing (M2)", jobs-api.md "Routing (M2)", mcp-tools.md "Queue and routing tools: schemas (M2)"), M2-06 (auto-approve, merged first: both touch jobs and policy)

## Goal
Build routing exactly as ADR-0046 says: the printer is picked when the job is queued (for a model, before slicing); uploaded G-code is never routed; "best" is hard constraints (connected, not held, idle or queue-able, build volume fits, material and nozzle match, the agent's allow-list) then a fixed order (fewest jobs ahead, can start now, least recently used, printer ID); the approval mode is never a criterion. An approval is bound to one printer and one G-code SHA-256; a token is never minted for another printer than the one approved. A job is re-routed only when its printer can no longer run it, only to printers with the same slicing profile (`slice_profile_sha256`), and then needs a new approval (under auto-approve, a new decision). A held or delivering job is never re-routed. `GET /v1/jobs/{id}/route`, the `best` bodies, the `job.rerouted` event, the `queue_job`/`request_print` `printer: "best"` and `pick_best_printer` tools: move the M2 schema section in mcp-tools.md into the served sections with the code. `Picked for you` and `PrinterPicker` on the phone and in the window.

## Owns (may create and change)
- services/api/src/jobs/**, services/api/src/slicing/** (the profile hash), services/api/src/tools/**, services/api/crates/policy/** (routing facts only), services/api/src/assistant/cards.rs (if a card changes)
- apps/mobile/src/**, apps/bridge/ui/**, packages/client/**
- docs/specs/mcp-tools.md, jobs-api.md, job-lifecycle.md (routing, as built)

## Must not touch
- Auto-approve rules (M2-06's), network printers (M2-04's), the gate
- Accepted ADRs

## Done when (proof)
- [ ] `routing_best_is_deterministic`, `routing_hard_constraints_exclude_printer`, `routing_respects_allow_list`, `routing_never_uses_approval_mode`, `uploaded_gcode_is_never_routed`, `no_printer_available_makes_nothing`, `approval_names_routed_printer_and_gcode`, `reroute_after_approval_needs_new_approval`, `token_never_minted_for_another_printer_than_approved`, `reroute_only_to_same_slicing_profile`, `reroute_under_auto_approve_decides_again`, `held_or_delivering_job_never_rerouted`
- [ ] `schemas_match_spec` with the M2 schemas in the served sections
- [ ] An e2e test with two fake printers: `best` picks the idle one; the approval names it
- [ ] `just check` passes; no new warnings
