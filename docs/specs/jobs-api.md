# Jobs, approvals and the kill switch: HTTP API (draft v0)

The routes the app and the tray use for print jobs, approval requests, the kill switch and in-app notifications (M1-10). They call the same application services as the agent tools (`services/api › jobs`, ADR-0012, ADR-0021); a route holds no rule of its own. The job states and their rules are in `job-lifecycle.md`; the checks are the server policy in `safety-policy.md` ("Server policy (layer 1)").

Every route is under `/v1/…`, needs a credential (`safety-policy.md`, "Phone pairing and agent credentials") and is served on both listeners. Errors are `{"error": {"code", "message", …}}`. **Human-only** routes answer an agent credential `403 human_only` before reading the body, and log the attempt; a removed phone's credential is refused (`401`), and the service checks the person again with the policy, so a phone removed while its request is in flight gets `403 phone_removed`.

**Person** routes (pause, set a temperature, home; M1-18) are the person's own buttons in the app and the tray. They are not human-only actions (an agent with `control` does the same through `pause_job`, `set_temperature` and `home`, `mcp-tools.md`), but the HTTP route takes a person only, like the human-only ones: an agent credential gets `403 human_only` and the attempt is logged, so every agent action goes through the tool layer and its `tool.called` log (ADR-0021).

## Objects

**Job** (`{job}`): the job service's view (`jobs::JobView`) and three fields for the app (`printer_name`, `approval_request_id`, `routed_from_name`):

| Field | Type | Meaning |
|---|---|---|
| `job_id` | `job_…` | The job. |
| `printer_id`, `printer_name` | | Its printer and the printer's name (`null` if the printer was removed). |
| `file_id` | `fil_…` | The uploaded file it prints. |
| `name` | string | Display name (the file's name unless given). |
| `state` | string | A print job state (`job-lifecycle.md`), snake_case. |
| `pause_reason` | string? | For `paused`: `command`, or `fault:<reason>` (`fault:runout`, `fault:panel`, …). |
| `reason` | string? | Why it failed, was cancelled, was not delivered, or was refused, for people. |
| `held` | bool | Held by the kill switch until a person releases the queue. |
| `queue_position` | int? | 1 = next on its printer; only while `queued`. |
| `approval` | `{code, message}`? | Why it needs (needed) a person's approval: the policy's reason. |
| `approval_request_id` | string? | The open approval request (`apr_…`), while `awaiting_approval`. |
| `queued_by` | `{kind, id}` | Who created it: `person` (`tray`, `phone:<id>`) or `agent` (`agt_…`). |
| `routing` | `fixed` \| `best` | M2: whether it named its printer or asked for the best one ("Routing (M2)"). |
| `routed` | `{at, from_printer_id?, reason}`? | M2: the last time the router placed or moved it; `reason` `picked` or a re-route reason (`printer_removed`, `printer_disabled`, `printer_offline`, `printer_error`, `needs_person`, `not_accepting`). |
| `waiting_for` | `printer`? | M2: a job to re-route that found no other printer. |
| `routed_from_name` | string? | M2: the name of the printer it was moved from, for `Moved from <printer>`; `null` when it was not moved or that printer was removed. |
| `slice_profile_sha256` | sha256? | M2: the slicer profile its G-code was made with, for a job Refab sliced; `null` for uploaded G-code. |
| `created_at`, `updated_at` | timestamp | |

**Approval request** (`{approval_request}`): everything an approval card shows comes from here, never from an agent (ADR-0022).

| Field | Type | Meaning |
|---|---|---|
| `approval_request_id` | `apr_…` | |
| `job_id`, `job_name` | | |
| `status` | `pending` \| `approved` \| `denied` \| `expired` | `expired`: the job left `awaiting_approval` another way (cancelled, kill switch). |
| `printer_id`, `printer_name` | | |
| `material` | string | From the G-code's slicer comments; `unknown` when it does not say. |
| `nozzle_c`, `bed_c` | int | The highest nozzle and bed targets in the G-code. |
| `estimated_s` | int? | The slicer's estimate, if the G-code has one. |
| `requested_by` | `{kind: agent \| person, name}` | The agent grant's name, or `Tray` / the phone's name. |
| `reason` | `{code, message}` | Why a person must approve (the policy's reason, e.g. `always_ask`). |
| `bed_clear_required` | bool | The printer's `safety.require_bed_clear`, resolved. |
| `gcode_sha256` | sha256 | M2: the G-code this request approves; with `printer_id`, what the approval is bound to. |
| `routed` | bool | M2: the router chose the printer (`routing: best`); the card says `Picked for you`. |
| `created_at` | timestamp | |

**Event** (`AppEvent`): `{event_id, at, kind, title, detail?, job_id?, printer_id?, approval_request_id?, design_id?, project_id?}` (`design_id` and `project_id` on the `design.*` kinds). `kind` is one of `job.awaiting_approval`, `job.awaiting_bed_clear`, `job.rerouted` (M2), `auto_approve.off` (M2: auto-approve was turned off on a printer, with the reason), `job.started`, `job.completed`, `job.failed` (also not delivered), `job.cancelled`, `job.needs_attention` (a fault pause, with the reason), `printer.changed`, `settings.changed` (also the kill switch released), `kill_switch.engaged`. Design events (`design.*`, P1) are listed in "Designs". Events never carry a secret, and never tell an agent what a person did.

## Jobs
| Route | Who | Body | Answer |
|---|---|---|---|
| `GET /v1/jobs?printer_id=&active_only=&limit=` | `view` | | `200 {jobs: [job]}`, newest first; `limit` 1–200, default 50 |
| `GET /v1/jobs/{job_id}` | `view` | | `200 {job}` |
| `POST /v1/jobs` | `prepare` | `{printer_id, file_id, name?}`; from M2 `{printer: "best", file_id, name?}` in place of `printer_id` ("Routing (M2)") | `201 {job}`: `ready` for G-code; a `mesh` or `cad` file is sliced (`slicing`, then `ready` or `failed`; `job-lifecycle.md`, "Slicing"). Refused with nothing made: `409 slicer_missing`, `409 profile_incomplete`, `409 model_too_large`, `409 model_not_sliceable` (a file of another kind), `409 design_not_approved` |
| `POST /v1/jobs/{job_id}/request-print` | `print` | `{}`; from M2 `{printer: "best"}` | `200 {job}`: `awaiting_approval` (with `approval`), `queued`, or later; a refusal is `403` with the policy's code (`suspended_by_kill_switch`, `over_cap`, …) and the job stays `ready` |
| `GET /v1/jobs/{job_id}/route` | `view` | | M2: `200 {route}`, what the router would choose now, changing nothing ("Routing (M2)") |
| `POST /v1/jobs/{job_id}/approve` | human-only | `{approval_request_id, bed_clear_confirmed}` | `200 {job}` (`queued`); `409 approval_not_pending` if that request is not the job's pending one |
| `POST /v1/jobs/{job_id}/deny` | human-only | `{approval_request_id}` | `200 {job}` (`cancelled`, reason "denied") |
| `POST /v1/jobs/{job_id}/bed-clear` | human-only | `{confirmed: true}` | `200 {job}`; `409 not_awaiting_bed_clear` unless the job is `awaiting_bed_clear` |
| `POST /v1/jobs/{job_id}/cancel` | human-only | `{}` or none | `200 {job}` (`cancelled`); `409 job_final` for a final job. Agents cancel with `cancel_job` (`control`) |
| `POST /v1/jobs/{job_id}/resume` | human-only | `{}` or none | `202 {job}`: `job.resume` sent; after a fault pause it carries a `human` approval token (gate rule 8) |
| `POST /v1/jobs/{job_id}/pause` | person | `{}` or none | `202 {job}`: `job.pause` sent (see "Pause"); `409 job_not_printing` unless the job is `printing`, `409 printer_not_printing` unless the printer reports printing, `409 bridge_offline`. Agents pause with `pause_job` (`control`) |

`queue_job` and `request_print` (agent tools) and these routes call the same services. Who approves and when is recorded with the person's activity ID (`tray` or `phone:<id>`) and, in the token, the person's `usr_…` ID (the tray's fixed one, or the phone's own).

**A removed phone's approval** (`safety-policy.md`, "A removed phone's approval"). An Approve tap from a phone counts only while that phone is still paired. (A job a phone requested itself is refused once the phone is removed, `phone_removed`, and fails, as before.) If the phone is removed before the job's token is minted, the runtime refuses it at the next check (before `job.prepare`, and again at mint): nothing is sent, the job moves to `awaiting_approval` with `approval.code` `approver_removed` and a new approval request (`job.awaiting_approval`), and `job.approval_withdrawn` is written to the activity log. A person approves it again from the tray or a paired phone.

**Bed-clear at start time (ADR-0015, ADR-0023).** If the printer requires bed-clear, a person's confirmation is needed for each start, except a start under auto-approve, where the person's standing acknowledgment stands in for it ("Auto-approve (M2)"). A tick on the approval card (`bed_clear_confirmed: true`) counts only if the job's token is minted within **120 s** of it; otherwise, and for every retry, the job waits in `awaiting_bed_clear`, the app and the PC are told (`job.awaiting_bed_clear`), and a person confirms with `bed-clear`. A confirmation is used by one start only. No rule, setting or agent ever supplies a per-print confirmation; the standing acknowledgment is a person's too, given in human-only UI.

**Auto-approve (M2).** ADR-0023, ADR-0047; the rules are `safety-policy.md`, "Approval modes"; M2-06 builds them.
- `request_print` by an agent on a printer in `auto_approve`: the policy decides with the list in "When a start needs no person". `allow` (a `standing` approval) moves the job to `queued` with no approval request; `needs_human` moves it to `awaiting_approval` with `approval.code` naming the rule that failed (`agent_not_auto_approved`, `over_auto_approve_limit`, `daily_limit_reached`, `auto_approve_off_on_pc`, `unconfirmed_setup_value`, …) and its message ("PETG needs an 80 °C bed, over the 70 °C auto-approve limit").
- When the job is next on an idle printer with its file in the bridge's cache, the server checks the policy again and mints the standing token (at most 120 s, for this job and printer) and sends `job.start` at once. If the check fails now, no token is minted and the job moves to `awaiting_approval` with the reason: auto-approve never starts a job on terms that no longer hold.
- No `awaiting_bed_clear` for a standing start: the token carries `bed_clear: standing_ack`. A job a person approved by tap, or queued themselves, keeps a `human` approval, and where the printer requires bed-clear a person confirms it for that start as under `always_ask` (the protocol pairs `standing_ack` only with a `standing` approval).
- **Ending it.** The events in `safety-policy.md` ("What ends it") turn `auto_approve` off on the printer as a settings version by `system` (`approval_mode: always_ask`, the acknowledgment unset), with the reason in the version and the activity log (`auto_approve.turned_off`, `detail.reason`: `fault_pause`, `printer_error`, `job_failed`, `job_cancelled`, `stopped`, `bridge_interruption`, `kill_switch`, `connection_changed`, `identity_check`, `ack_expired`, `printer_removed`), the bridge gets `config.sync`, and the app and the PC get `auto_approve.off` ("Auto-approve is off on Ender 3: the print was stopped"). Jobs already `queued` on it under a standing approval go to `awaiting_approval`.
- **Turning it on and renewing** is a person's settings change (`PATCH /v1/settings/printer/{printer_id}`, human-only) that sets `approval_mode: auto_approve` with `auto_approve.bed_clear_ack` `{user, printer, at}` in the same change (`422 bed_clear_ack_required` otherwise). The client sends `auto_approve.bed_clear_ack` as `true`, or as an object with any of `user`, `printer` and `at`; the server fills `user` from the credential, `printer` from the route and `at` from its own clock, and refuses (`bed_clear_ack_required`) a value that names another person or printer, an `at` more than 60 s from its clock, or any other key. A revert is never filled: it cannot write the acknowledgment. Renewing writes a new acknowledgment the same way while the mode is on.
- A rejected standing start (`auto_approve_not_allowed_locally`) fails the job, as every final reason does; the agent and the person are told the bridge refused it on the PC.

## Routing (M2)
ADR-0046; the router is `configuration.md`, "Routing rules"; the transitions are `job-lifecycle.md`, "Routing (M2)". M2-05 builds it.
- **Asking for the best printer.** `POST /v1/jobs` (and `queue_job`, `slice`) takes `printer: "best"` in place of `printer_id`, for a model file or a design version only. Exactly one of the two: both or neither is `400 bad_request`. An uploaded G-code file with `best` is `400 bad_request` (`routing_needs_a_model`). The router picks the printer before the job is made; with no candidate, `409 no_printer_available` with `detail.printers` (each printer the caller may see, with the first constraint it failed), and nothing is made. The job then has `routing: best` and `routed.reason: picked`.
- **At request time.** `POST /v1/jobs/{job_id}/request-print` with `{printer: "best"}` on a `ready` job may first move it to a printer with the same slicing profile and fewer jobs ahead, and marks it `routing: best`; the policy then decides for the printer it is on. A job that is not `ready` is `409 job_not_ready`.
- **What the router would do.** `GET /v1/jobs/{job_id}/route` → `{route: {printer_id?, candidates: [{printer_id, name, eligible, reason?, jobs_ahead, can_start_now}]}}`, in the router's order, eligible ones first, `printer_id` the choice or `null`; only printers the caller may see. It changes nothing. `pick_best_printer` (`mcp-tools.md`) reads the same.
- **Approvals name the printer.** The approval request carries `printer_id` and `gcode_sha256`, and the card shows the printer (`Picked for you` when the router chose it). Approving is approving that print on that printer. A job moved after its approval asks again (`approval.code` `approval_printer_changed`), and the token is minted only for the printer and G-code of the approval. Under auto-approve a moved job is decided again for the new printer.
- **Re-routing** is the system's (`job-lifecycle.md`): `job.rerouted` tells the app and the PC (`title` "<job> moved to <printer>: <old printer> is offline"), `job.routed` is in the activity log. A held job is never re-routed.
- **As built (M2-05).** These read the rules of `configuration.md`, "Routing rules", for the cases it leaves open:
  - `routing_needs_a_model` is its own code: `400 routing_needs_a_model` for `POST /v1/jobs` with `best` and a G-code file, and for `request-print` with `{printer: "best"}` on a job made from uploaded G-code (it has no slicing profile, so it can never move); nothing changes. For an agent it is the tool error `routing_needs_a_model`, logged as an error like `bad_input`.
  - A model not sliced yet is matched by what slicing would use: the material asked for (only `slice` takes one; `POST /v1/jobs` and `queue_job` slice in the printer's loaded material), else the printer's first loaded material (a printer with none loaded fails `material_not_loaded`); the nozzle and the caps only need to be known (the job is sliced for that nozzle, with the material preset's temperatures); the model's bounding box fits as `slice` would fit it (as it is or turned by multiples of 90°); G-code's extents fit as they are. A STEP model is measured by the slicer, so its size is not a constraint before slicing.
  - `no_printer_available` is `409` with `detail.printers` (`[{printer_id, name, reason}]`); with the kill switch engaged nothing is routed and the call is `403 suspended_by_kill_switch`.
  - `GET /v1/jobs/{job_id}/route` and `pick_best_printer` rank for a `ready` (or later) job with constraint 8, and for a job not sliced yet (or a model `file_id`) without it. A candidate's `reason` is `null` when it is eligible.
  - The approval request (`{approval_request}`) carries `gcode_sha256` and `routed`; approving records the request's printer and G-code on the job, and the token is minted only while the job's printer and G-code hash are those (`approval_printer_changed` otherwise: the job goes back to `awaiting_approval` through `queued`). A person's own `request-print` that the policy allows, and a standing decision, are recorded the same way.

## Approval requests
| Route | Who | Answer |
|---|---|---|
| `GET /v1/approvals/{approval_request_id}` | `view` | `200 {approval_request}` |

A request is created each time a job moves to `awaiting_approval`, and the app and the PC are told (`job.awaiting_approval` with its `approval_request_id`). One job has at most one pending request.

## Kill switch
| Route | Who | Body | Answer |
|---|---|---|---|
| `GET /v1/kill-switch` | `view` | | `200 {kill_switch: {engaged, engaged_at?, engaged_by?}}` |
| `POST /v1/kill-switch` | human-only | `{}` or none | `200 {kill_switch, cancelled: [job_id], held: [job_id], printers: [printer_id], grants: [agent_id]}` |
| `POST /v1/kill-switch/release` | human-only | `{}` or none | `200 {kill_switch, released: [job_id], grants: [agent_id]}` |

Engaging it (`safety-policy.md`, "Agent-specific protections"; ADR-0023): every running job (`delivering`, `awaiting_bed_clear`, `starting`, `printing`, `paused`) is cancelled and `job.cancel` is sent; every `queued` job is held, and any job queued while it is engaged is held too; auto-approve is turned off on every printer and its standing acknowledgment cleared (a settings version by the person, then `config.sync`); every agent grant, the Assistant's too, is suspended to `view`. Pressing it again changes nothing more.

Everything engaging it stores (jobs cancelled, queue held, auto-approve off, grants suspended) is one database transaction, logged as the person who pressed it. The tool layer reads the kill switch only through each grant's `suspended` flag, so every grant, the Assistant's included, has `suspended` set.

Releasing it is one separate, human-only action (`POST /v1/kill-switch/release`), the person re-enabling things: the held jobs are released into the queue (each is checked against the policy again before it starts), and the grants the kill switch suspended get their scopes back. Auto-approve stays off: turning it back on needs the acknowledgment again.

## Fault resume
`POST /v1/jobs/{job_id}/resume` needs the job `paused` and the printer reported paused. After a fault pause (`runout`, `thermal`, `error`, `failed_print`, `interrupted`, `panel`) the server mints a `human` token for the person (`by_user`, now; no bed-clear) bound to the device, printer, job and G-code hash, life at most 10 minutes, and sends it in `job.resume`. After a plain pause (`command`) no token is sent. Agents resume with `resume_job` (`control`): after a fault it answers `403 needs_human`, in every approval mode.

## Pause
`POST /v1/jobs/{job_id}/pause` is Control class, the stop direction (`safety-policy.md`, "Action classes"): the policy allows it to any person, and to an agent with `control` on its printer (`pause_job`). The job must be `printing` and the printer must report `printing`. The server sends `job.pause` through the job runtime, a new command with its own ID and an expiry of the printer's command lifetime (ADR-0016), once, and logs `job.pause_sent` with the command's ID. While that command is still open (not expired, and not acked `expired`, `duplicate` or `rejected`), another pause of the same job sends nothing more and answers `202 {job}` as it stands: a double tap or a retried request never sends a second `job.pause`. Once it has closed without the printer pausing, a new pause sends a new command. The job moves to `paused` (`pause_reason: command`) when the bridge reports the printer paused for a command; until then the answer shows it `printing`. Resuming after it is a plain resume (`control`, no token).

## Printer controls
The manual controls the hardware checklist needs (M1-18). Heat / move class (`safety-policy.md`, "Action classes"): not human-only, so a person (tray or paired phone) uses these routes and an agent with `control` uses `set_temperature`, `home` and `move_axes`. Both call the same fleet services, which go through the policy before anything is sent.

| Route | Who | Body | Answer |
|---|---|---|---|
| `POST /v1/printers/{printer_id}/temperature` | person | `{heater: "nozzle" \| "bed", index?: 0, target_c}` | `202 {sent: {type: "printer.set_temperature", heater, index, target_c}}` |
| `POST /v1/printers/{printer_id}/home` | person | `{axes: ["x", "y", "z"]}`, at least one, each at most once | `202 {sent: {type: "printer.home", axes}}` |
| `POST /v1/printers/{printer_id}/move` | person | `{x_mm?, y_mm?, z_mm?, feedrate_mm_min?}`, a relative jog | `202 {sent: {type: "printer.move", x_mm?, y_mm?, z_mm?, feedrate_mm_min?}}` |
| `POST /v1/printers/{printer_id}/query` | person | `{query}`: `firmware_info` \| `position` \| `endstops` \| `temperatures` \| `settings` \| `bed_mesh` | `200 {query, data, lines, truncated?}`, as the `query_printer` tool (`mcp-tools.md`) |

`target_c` is °C, a number from 0; `0` turns the heater off. `index` (0–7, default 0) picks the nozzle on a printer with several. A move is relative, in mm, + or -: at least one of `x_mm`, `y_mm` and `z_mm` other than 0, each at most the printer's build volume on that axis either way (`machine.build_volume_mm`, lowered by `capabilities.build_volume_mm` when both are known) and never more than 500 mm (the limit when the build volume is unknown); `feedrate_mm_min`, if given, above 0 and at most 12000 (left out, the bridge's default of 1200 mm/min). An axis of 0 is left out of the command sent. A body that does not fit (another heater, a negative or missing target, no axes, an axis named twice, a move with no distance, a distance over the limit, a feed rate out of range, an unknown field) is `400 bad_request`, and nothing is sent.

The policy decides (`safety-policy.md`, "Server policy (layer 1)"), and its refusal is `403` with its code and message; nothing is sent:
- the printer must exist on this install (`printer_not_on_install`) and be enabled (`printer_disabled`), and from M2 not be held for an identity check (`identity_check`);
- it must be `idle` or `paused` (`printer_not_idle`);
- `heat` (temperature) or `move` (home, move) must be in `safety.allowed_remote_actions` (`action_not_allowed`);
- a target above 0 must be within the heater's effective cap (`over_cap`); an unknown cap refuses it (`cap_unknown`);
- for an agent: the `control` scope, the printer in its allow-list, and not suspended by the kill switch (`suspended_by_kill_switch`).

**A target of 0 (heater off)** is stop-direction (`safety-policy.md`, "Server policy (layer 1)", check 4): of the rules above only the printer on this install and, for an agent, `control`, its allow-list and the kill switch apply. It is sent in any printer state (while printing too), on a printer that is not enabled or is held for an identity check, and without `heat` in `safety.allowed_remote_actions`, as the bridge's gate allows it.

Once allowed, the command goes to the printer's bridge once, as a new command with its own ID and an expiry of the printer's command lifetime (`command_expiry_s`, 1–600 s; ADR-0016), never re-sent (ADR-0003); `409 bridge_offline` when the bridge is not connected. The bridge's gate checks it again (gate rules 1–5, 8 and 9: expiry, dedupe, clock, synced settings, allowed command set, printer state, caps). Each send, or failure to send, is in the activity log as `printer.set_temperature`, `printer.home` or `printer.move`, with the actor, the printer and the command's fields.

**A query** (`/query`) is Observe class, not Heat / move: it reads only, so it needs the printer on this install, not held for an identity check and `idle` or `paused`, and nothing else (not enabled, no allowed remote action). It goes to the bridge as `printer.query` once and the route waits up to 15 s for the answer; its failures are those of the `query_printer` tool (`query_refused`, `query_failed`, both `409` with the bridge's `reason` in `detail`). It is logged as `printer.query`.

**One command lifetime.** Every command the server sends for a printer's work carries that printer's command lifetime, the same as `job.pause` and the job runtime's commands (`job.prepare`, `job.start`, `job.resume`, `job.cancel`): the manual controls, Stop Printer (`printer.emergency_stop`) and `printer.remove`. Only commands that configure or look for printers (`config.sync`, `discovery.*`, `printer.add`, `printer.update`) keep the Device Hub's default of 60 s.

## Notifications
| Route | Who | Answer |
|---|---|---|
| `GET /v1/notifications?after=<event_id>` | `view` | `200 {events: [event]}`: the last 200 events, oldest first; with `after`, only those after it (an unknown `after` gives all 200) |

While the app is open it gets the same events live on its socket (`GET /v1/app/socket`, M1-14). On the PC, the server sends the tray a `notification` message (`supervision-channel.md`) for the events `notifications.windows` lists, outside the printer's quiet hours with `no_notifications`.

## Designs
Photos → CAD (P1; `photos-to-cad.md`, `job-lifecycle.md` "Design states"). P1-09 builds these routes over the same services as the design tools (`mcp-tools.md`, "Design tools"); P1-04 the compute routes; P1-07 the scale card's PDF. Projects, which hold every design, have their own routes in `projects.md`, "HTTP API".

**Objects.** A **design** (`{design}`) and a **version** (`{version}`) are exactly the `Design` and `DesignVersion` of `mcp-tools.md`, "Design tools: schemas": the same service builds them for both. **Compute** (`{compute}`) is its `ComputeStatus`. A **photo** is `{file_id, index, bytes, width_px, height_px, sha256, created_at}`.

| Route | Who | Body | Answer |
|---|---|---|---|
| `GET /v1/designs?project_id=&state=&limit=` | `view` | | `200 {designs: [design]}`, newest first; `state` one state or `active` (not final, the default) or `all`; `limit` 1–200, default 50 |
| `GET /v1/designs/{design_id}` | `view` | | `200 {design, version}`: `version` is the latest, or `null` |
| `GET /v1/design-versions/{version_id}` | `view` | | `200 {version}` |
| `GET /v1/designs/{design_id}/photos` | `view` | | `200 {photos: [photo]}`, in order |
| `POST /v1/designs/{design_id}/photos` | person | the JPEG (`Content-Type: image/jpeg`) | `201 {photo, photos: <count>}`; the same bytes again answer `200` with the stored photo (a retried upload is stored once); `409 not_capturing`, `409 too_many_photos` (200), `413 too_large` (20 MiB), `422 bad_photo` |
| `DELETE /v1/designs/{design_id}/photos/{file_id}` | person | | `200 {photos: <count>}`; `409 not_capturing` |
| `POST /v1/designs/{design_id}/capture/finish` | person | `{scale_bar_mm}`, 90–110 | `202 {design}` (`reconstructing`); `409 not_capturing`, `409 not_enough_photos` (20), `409 engine_missing`, `400 bad_request` |
| `POST /v1/designs/{design_id}/abandon` | person | `{}` or none | `200 {design}` (`abandoned`); `409 design_final`. Agents abandon with `abandon_design` (`design`) |
| `POST /v1/design-versions/{version_id}/approve` | **human-only** | `{}` or none | `200 {design, version}` (`approved`); `409 version_not_built`, `409 version_not_latest`, `409 design_not_in_review` |
| `GET /v1/scale-card.pdf?paper=a4\|letter` | `view` | | `200`, `application/pdf` (`photos-to-cad.md`, "The scale card"); `paper` defaults to `a4` |
| `GET /v1/compute` | `view` | | `200 {compute}`, with `firewall` (`ok`, `missing` or `unknown`): whether Windows Firewall's inbound rule for phones is in place, read through the same reader as `refab-api firewall status` (`worker-protocol.md`, "The firewall rules"); `unknown` off Windows and when the read fails. Reading it changes nothing |
| `PUT /v1/compute/pin` | person | `{tier: "other_gpu" \| "cpu" \| null}` | `200 {compute}`; `null` removes the pin |
| `POST /v1/compute/detect` | person | `{}` or none | `202 {compute}` (`detecting: true`); a detection already running is joined |
| `POST /v1/compute/engine/hold` | person, tray only | none | `200 {compute}`; `409 scan_running` while a scan is submitted or runs; a phone gets `403 tray_only`, an agent `403 human_only` (`worker-protocol.md`, "Adding, updating and removing it") |
| `POST /v1/compute/engine/reload` | person, tray only | none | `200 {compute}`: reads the engine manifest again and ends the hold; same refusals |

- **Approving a design version is human-only** (`safety-policy.md`, "Designs (P1)"): an agent credential gets `403 human_only` before the body is read, and the attempt is logged. The server records the person (`tray` or `phone:<id>`), the time, and the SHA-256 of each of the version's design outputs: its STEP, STL, 3MF, each piece's STL and the plate (`photos-to-cad.md`, "Approval of a design version"). Slicing any of them, by design or by `file_id`, is refused (`design_not_approved`) unless the file still has that hash. The version's `approved` shows them as `hashes`, by output name. A re-read of the project's folder that finds one of them changed withdraws the approval (`projects.md`, "The manifest"): the version goes back to `built` and the design to `review` with `state_reason` `reapproval_needed`. It is not an approval to print: every print job from the version needs its own approval.
- **Photos, capture, abandon, the pin and detection are person routes**, like pause (above): a person's own buttons in the capture card, the 3D preview card, the tray and the app's Settings. An agent gets `403 human_only`. Agents never send photos; they abandon with `abandon_design` and read the pin with `get_compute_status`.
- The pin is not a safety setting (`photos-to-cad.md`, "A pinned lower tier"); each change is logged as `compute.pin_changed` with the person and the old and new values.
- Photos are checked from the JPEG header (format, 1600–8192 px on the long edge) and stored as files of role `photo` in the design's project; location fields the app missed are removed before storing.

**Events.** Design events are `AppEvent`s (above) with `design_id` and `project_id` added: `design.needs_photos` (back to `capturing` with `more_photos_needed`, and why), `design.ready_for_intake` (the scan or model is clean), `design.version_built` (a version is ready for review, with its number), `design.approved` (a person approved a version), `design.failed` (with the reason). Progress is not an event: the app gets `design.progress` on its socket (`app-socket.md`), and anyone else polls `GET /v1/designs/{design_id}`.

**As built (P1-18).** The design service publishes each event once its change is committed: `design.needs_photos` when a scan goes back from `reconstructing` or `cleaning` to `capturing` with `more_photos_needed` (title "<name>: more photos needed", `detail` the reason with its code); `design.ready_for_intake` when `cleaning` ends in `intake` ("<name>: the scan is ready", or "the model"); `design.version_built` when `modeling` ends in `review` ("<name>: version <n> is ready for review"); `design.approved` ("<name>: version <n> approved for printing"); `design.failed` ("<name> failed", `detail` the reason). A build that fails back to `intake` or `review`, a design created straight into `intake`, and an abandon publish nothing. They are kept like every event (`GET /v1/notifications`) and never shown as Windows notifications (`notifications.windows` has no design kind). Each carries the design's `design_id` and `project_id`, kept with the event (migration `0011_event_designs`); older kept events have neither.

## Slicer
The slicer the user installed on the PC (G-01; `job-lifecycle.md`, "Finding the slicer"; `desktop-app.md`, Settings › Slicer; `licensing.md`): which one Refab found, and the person's choice of program. Refab never bundles, downloads or changes a slicer; it only runs the program's own `--help` to ask it who it is, and later slices through its command line.

| Route | Who | Body | Answer |
|---|---|---|---|
| `GET /v1/slicer` | a person | | `200 {slicer}` |
| `POST /v1/slicer/find` | tray only | `{}` or none | `200 {slicer}` |
| `PUT /v1/slicer` | tray only | `{path}` | `200 {slicer}`; `400 bad_request`; `422 not_a_slicer` |

Every route is a person's: an agent credential gets `403 human_only` (logged), because the choice picks a program the PC runs (`configuration.md`, the slicer program's path: `user`, `safety`), and no tool reads or writes it. `POST` and `PUT` are tray only (a paired phone gets `403 tray_only`, logged): they run programs on the PC, and choosing one is done with the PC's own file dialog. The phone reads `GET` for its one read-only line.

**Slicer** (`{slicer}`):

| Field | Type | Meaning |
|---|---|---|
| `found` | `{kind, name, version, path}`? | The slicer Refab will use: `kind` `orcaslicer` \| `prusaslicer`, `name` `OrcaSlicer` \| `PrusaSlicer`, `version` as its banner says (`unknown` when it says none), `path` the program. `null` when none answers. |
| `how` | string? | How it was found: `chosen` (the person's choice), `install_folder` (where its Windows installer puts it), `path` (on the `PATH`), or `override` (`REFAB_SLICER_PATH`, for development). `null` with `found`. |
| `chosen` | string? | The program the person chose, or `null`. While it is set nothing else is tried, so a chosen program that no longer answers leaves `found` `null`. |
| `override` | bool | `REFAB_SLICER_PATH` is set: it wins over the choice and the search, and `PUT` and `POST …/find` still store and clear the choice but do not change `found`. |

**Finding it.** In order: `REFAB_SLICER_PATH` when set (development only), else the person's chosen program, else OrcaSlicer, then PrusaSlicer, where their Windows installers put them (`%ProgramFiles%`, `%ProgramW6432%`, `%LOCALAPPDATA%\Programs`), then the `PATH`. A program counts only when its own `--help` banner names OrcaSlicer or PrusaSlicer, within 20 s. What was found is kept for a minute; `GET` answers from it and asks again after that.

**`POST /v1/slicer/find`** (`Find again`) forgets the person's choice and searches again at once (the install folders, then the `PATH`), and answers what it found. Written to the activity log as `slicer.found` (`{kind, version, how}` or `{found: false}`).

**`PUT /v1/slicer`** (`Choose…`) takes `{path}`, the program the person picked in the file dialog: an absolute path (`400 bad_request` otherwise, or for a body with another field). The server runs it with `--help` as above and stores it only if the banner names OrcaSlicer or PrusaSlicer; anything else (no such file, a program that does not answer in 20 s, any other program) is `422 not_a_slicer` and nothing changes. The choice is stored in the data folder (`slicer.json`, `configuration.md`), is used from the next slice, and is written to the activity log as `slicer.chosen` (`{kind, version}`), a refusal as `slicer.choose_refused`. It is never in a back-up: it names a program on this PC.

## Activity
The activity log (`safety-policy.md`, "Agent-specific protections"): every agent action and every decision, with the actor, the action, the printer and the result. The Windows app's Activity page and Home's `Today` read it here; agents read it with `get_activity_log` (`view`, `mcp-tools.md`), never through this route.

| Route | Who | Answer |
|---|---|---|
| `GET /v1/activity?limit=&before=&actor=&printer_id=&since=&until=` | person | `200 {activity: [entry], next_before}`, newest first |

- **A person only**, like pause (above): the tray, or a paired phone. An agent credential gets `403 human_only` before the query is read, and the attempt is logged.
- **Query** (each optional): `limit` 1–500, default 100. `before`: an `activity_id`; only entries written before it (the next page). `actor`: an actor kind (`person`, `agent`, `bridge`, `system`) or one actor (`tray`, `phone:<phone_id>`, `agt_…`, a `dev_…`). `printer_id`: entries about that printer. `since`, `until`: Unix seconds, inclusive. A value that does not fit is `400 bad_request`; an unknown `before` gives the newest entries.
- **Entry**: `{activity_id, at, actor_kind, actor_id, action, printer_id, subject, result, detail}`: `at` in Unix seconds; `actor_kind` `person` (`actor_id` `tray` or `phone:<phone_id>`), `agent` (`agt_…`), `bridge` (`dev_…`) or `system` (none); `action` such as `job.approved` or `settings.changed`; `result` `ok`, `refused` or `error`; `detail` an object of non-secret facts (codes, keys changed, counts).
- `next_before` is the last entry's `activity_id` when the page was full (more may follow), else `null`.
- **No secret, ever.** Entries are written with IDs and codes, never an access code, a token, a key, a signed URL or a QR payload (`services/api › activity`). The reader checks again: a `detail` field whose name says it holds a secret (`token`, `secret`, `password`, `access_code`, `api_key`, `credential`, `authorization`, `sig`, `signature`, `payload`, or a name ending in one of them) is answered as `"[removed]"`, at any depth.
- The log is append-only (the database refuses changes and deletions), and reading it changes nothing.

## Back-up and restore
The person's own copy of the install's data (`desktop-app.md`, Settings › Data; ADR-0028: one data set per install, in `refab.db` and the `files` folder). Both routes are **tray only**: a paired phone gets `403 tray_only`, an agent `403 human_only`, before the body is read, and each refusal is logged. The Windows app calls them with the tray credential from Rust (`back_up`, `restore_backup`); the archive never passes through the web view.

| Route | Who | Body | Answer |
|---|---|---|---|
| `POST /v1/backup` | tray only | none | `200`, `application/zip`, streamed (`Content-Disposition: attachment; filename="refab-backup-YYYY-MM-DD.zip"`); `409 job_delivering` |
| `POST /v1/restore` | tray only | the back-up (`application/zip`), at most 16 GiB | `202 {restore: {created_at, app_version, schema_version, files, bytes}, restart: true}`; `409 printer_not_idle`, `409 job_active`, `409 kill_switch_engaged`, `413 too_large`, `422 bad_backup`, `422 backup_too_new` |

**The back-up** is a ZIP archive (deflate), refused while any job is `delivering` (`409 job_delivering`: its G-code is on its way to a printer; try again in a minute). Printing goes on while it is made. Its entries, in order:
1. `backup.json`: `{format: 1, app_version, created_at (RFC 3339, UTC), schema_version (the database's latest migration), files (count), bytes (their total)}`;
2. `refab.db`: a consistent copy of the database taken at one moment (SQLite `VACUUM INTO`), never the live file;
3. `files/<path>`: every regular file of the files folder, by its path under it (`/` between folders). Links and anything that is not a regular file are left out.

It never holds the `secrets` folder: printer access codes, the model API keys and the signing keys are DPAPI-encrypted for this Windows user and stay on this PC (rule 5). The database holds no secret: tokens and credentials are stored only as hashes. `backup.created` is written to the activity log with the person, the file count and the size.

**Restore** replaces the install's data with a back-up's. It is refused, before the body is read:
- unless every printer is idle: each printer's last reported state is `idle` or `offline` (or it has never reported), with no job on it (`409 printer_not_idle`, naming the printers);
- while any job is `delivering`, `awaiting_bed_clear`, `starting`, `printing` or `paused` (`409 job_active`);
- while the kill switch is engaged (`409 kill_switch_engaged`): release it first.

Then the body goes to a temporary file (at most 16 GiB, `413 too_large`) and is checked as hostile, like a project import (`projects.md`, "Export and import"): the first entry must be `backup.json` with `format: 1`; every other entry is `refab.db` (exactly one) or `files/` followed by a path of plain segments (no `..`, no empty, absolute, drive or device part, no backslash or colon); no links, directories, encrypted entries, codecs other than stored and deflate, or duplicate names; sizes bounded before reading (entries 1 000 000, total 64 GiB, each entry at most 200 times its compressed size). `refab.db` must be a SQLite database whose recorded migrations are all ones this server knows (`422 backup_too_new` when it was made by a newer Refab); the staged copy is migrated to this server's schema before anything else touches it. The first problem is the answer (`422 bad_backup` with one sentence), and nothing changes.

A back-up that passes is **staged**, not applied: it is unpacked to `<data folder>\restore\` (`refab.db`, `files\`, `restore.json`, written last). In the staged database, never the live one, the server then makes the restored data safe to start from, as a revert does (`configuration.md`, "Versions and revert"):
- every job not final (`completed`, `failed`, `cancelled`, `not_delivered`) is `cancelled` with the reason `Restored from a back-up.`, its transition by `system`; nothing from the back-up is queued, delivered or started;
- every `pending` approval request is `expired`;
- on every printer, `approval_mode` is `always_ask` and `auto_approve.bed_clear_ack` is cleared, as a settings version by `system`: a standing acknowledgment is never restored;
- `backup.restored` is appended to its activity log, with the person.

The answer is `202` with `restart: true`; `backup.restore_staged` is written to the live log. The live data is untouched until the server stops.

**Applying it** is the tray's, because the server cannot replace its own open database: it restarts the server as for any planned change (`supervision-channel.md`), only while no printer is active by the bridge's own state, and while the server is stopped it moves `refab.db` (with `refab.db-wal` and `refab.db-shm`) and `files\` to `<data folder>\before-restore-<UTC time>\`, moves the staged `refab.db` and `files\` into their place, and removes `restore\`. A `restore\` without `restore.json` is not applied. The `secrets` folder is never touched. The server migrates the restored database when it starts; the bridge then gets its `config.sync` from it as after any start. Phones paired and grants made after the back-up was taken are not in it: they stop working, and the person pairs or creates them again.
