# Jobs, approvals and the kill switch: HTTP API (draft v0)

The routes the app and the tray use for print jobs, approval requests, the kill switch and in-app notifications (M1-10). They call the same application services as the agent tools (`services/api › jobs`, ADR-0012, ADR-0021); a route holds no rule of its own. The job states and their rules are in `job-lifecycle.md`; the checks are the server policy in `safety-policy.md` ("Server policy (layer 1)").

Every route is under `/v1/…`, needs a credential (`safety-policy.md`, "Phone pairing and agent credentials") and is served on both listeners. Errors are `{"error": {"code", "message", …}}`. **Human-only** routes answer an agent credential `403 human_only` before reading the body, and log the attempt; a removed phone's credential is refused (`401`), and the service checks the person again with the policy, so a phone removed while its request is in flight gets `403 phone_removed`.

**Person** routes (pause, set a temperature, home; M1-18) are the person's own buttons in the app and the tray. They are not human-only actions (an agent with `control` does the same through `pause_job`, `set_temperature` and `home`, `mcp-tools.md`), but the HTTP route takes a person only, like the human-only ones: an agent credential gets `403 human_only` and the attempt is logged, so every agent action goes through the tool layer and its `tool.called` log (ADR-0021).

## Objects

**Job** (`{job}`): the job service's view (`jobs::JobView`) and two fields for the app:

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
| `created_at` | timestamp | |

**Event** (`AppEvent`): `{event_id, at, kind, title, detail?, job_id?, printer_id?, approval_request_id?}`. `kind` is one of `job.awaiting_approval`, `job.awaiting_bed_clear`, `job.started`, `job.completed`, `job.failed` (also not delivered), `job.cancelled`, `job.needs_attention` (a fault pause, with the reason), `printer.changed`, `settings.changed` (also the kill switch released), `kill_switch.engaged`. Design events (`design.*`, P1) are listed in "Designs". Events never carry a secret, and never tell an agent what a person did.

## Jobs
| Route | Who | Body | Answer |
|---|---|---|---|
| `GET /v1/jobs?printer_id=&active_only=&limit=` | `view` | | `200 {jobs: [job]}`, newest first; `limit` 1–200, default 50 |
| `GET /v1/jobs/{job_id}` | `view` | | `200 {job}` |
| `POST /v1/jobs` | `prepare` | `{printer_id, file_id, name?}` | `201 {job}`: `ready` for G-code; a `mesh` or `cad` file is sliced (`slicing`, then `ready` or `failed`; `job-lifecycle.md`, "Slicing"). Refused with nothing made: `409 slicer_missing`, `409 profile_incomplete`, `409 model_too_large`, `409 model_not_sliceable` (a file of another kind), `409 design_not_approved` |
| `POST /v1/jobs/{job_id}/request-print` | `print` | `{}` | `200 {job}`: `awaiting_approval` (with `approval`), `queued`, or later; a refusal is `403` with the policy's code (`suspended_by_kill_switch`, `over_cap`, …) and the job stays `ready` |
| `POST /v1/jobs/{job_id}/approve` | human-only | `{approval_request_id, bed_clear_confirmed}` | `200 {job}` (`queued`); `409 approval_not_pending` if that request is not the job's pending one |
| `POST /v1/jobs/{job_id}/deny` | human-only | `{approval_request_id}` | `200 {job}` (`cancelled`, reason "denied") |
| `POST /v1/jobs/{job_id}/bed-clear` | human-only | `{confirmed: true}` | `200 {job}`; `409 not_awaiting_bed_clear` unless the job is `awaiting_bed_clear` |
| `POST /v1/jobs/{job_id}/cancel` | human-only | `{}` or none | `200 {job}` (`cancelled`); `409 job_final` for a final job. Agents cancel with `cancel_job` (`control`) |
| `POST /v1/jobs/{job_id}/resume` | human-only | `{}` or none | `202 {job}`: `job.resume` sent; after a fault pause it carries a `human` approval token (gate rule 8) |
| `POST /v1/jobs/{job_id}/pause` | person | `{}` or none | `202 {job}`: `job.pause` sent (see "Pause"); `409 job_not_printing` unless the job is `printing`, `409 printer_not_printing` unless the printer reports printing, `409 bridge_offline`. Agents pause with `pause_job` (`control`) |

`queue_job` and `request_print` (agent tools) and these routes call the same services. Who approves and when is recorded with the person's activity ID (`tray` or `phone:<id>`) and, in the token, the person's `usr_…` ID (the tray's fixed one, or the phone's own).

**Bed-clear at start time (ADR-0015).** If the printer requires bed-clear, a person's confirmation is needed for each start. A tick on the approval card (`bed_clear_confirmed: true`) counts only if the job's token is minted within **120 s** of it; otherwise, and for every retry, the job waits in `awaiting_bed_clear`, the app and the PC are told (`job.awaiting_bed_clear`), and a person confirms with `bed-clear`. A confirmation is used by one start only. No rule, setting or agent ever supplies it.

**Auto-approve (M1).** Standing tokens are minted from M2. Until then a start the policy would auto-approve asks a person instead (`approval.code` `auto_approve_not_available`).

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
The manual controls the hardware checklist needs (M1-18). Heat / move class (`safety-policy.md`, "Action classes"): not human-only, so a person (tray or paired phone) uses these routes and an agent with `control` uses `set_temperature` and `home`. Both call the same fleet services, which go through the policy before anything is sent.

| Route | Who | Body | Answer |
|---|---|---|---|
| `POST /v1/printers/{printer_id}/temperature` | person | `{heater: "nozzle" \| "bed", index?: 0, target_c}` | `202 {sent: {type: "printer.set_temperature", heater, index, target_c}}` |
| `POST /v1/printers/{printer_id}/home` | person | `{axes: ["x", "y", "z"]}`, at least one, each at most once | `202 {sent: {type: "printer.home", axes}}` |

`target_c` is °C, a number from 0; `0` turns the heater off. `index` (0–7, default 0) picks the nozzle on a printer with several. A body that does not fit (another heater, a negative or missing target, no axes, an axis named twice, an unknown field) is `400 bad_request`.

The policy decides (`safety-policy.md`, "Server policy (layer 1)"), and its refusal is `403` with its code and message; nothing is sent:
- the printer must exist on this install (`printer_not_on_install`) and be enabled (`printer_disabled`);
- it must be `idle` or `paused` (`printer_not_idle`), for a target of 0 too;
- `heat` (temperature) or `move` (home) must be in `safety.allowed_remote_actions` (`action_not_allowed`);
- a target above 0 must be within the heater's effective cap (`over_cap`); an unknown cap refuses it (`cap_unknown`). A target of 0 is always within the cap;
- for an agent: the `control` scope, the printer in its allow-list, and not suspended by the kill switch (`suspended_by_kill_switch`).

Once allowed, the command goes to the printer's bridge once, as a new command with its own ID and expiry from the Device Hub, never re-sent (ADR-0003, ADR-0016); `409 bridge_offline` when the bridge is not connected. The bridge's gate checks it again (gate rules 1–5, 8 and 9: expiry, dedupe, clock, synced settings, allowed command set, printer state, caps). Each send, or failure to send, is in the activity log as `printer.set_temperature` or `printer.home`, with the actor, the printer and the command's fields.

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
| `GET /v1/compute` | `view` | | `200 {compute}` |
| `PUT /v1/compute/pin` | person | `{tier: "other_gpu" \| "cpu" \| null}` | `200 {compute}`; `null` removes the pin |
| `POST /v1/compute/detect` | person | `{}` or none | `202 {compute}` (`detecting: true`); a detection already running is joined |

- **Approving a design version is human-only** (`safety-policy.md`, "Designs (P1)"): an agent credential gets `403 human_only` before the body is read, and the attempt is logged. The server records the person (`tray` or `phone:<id>`), the time, and the SHA-256 of the version's STL, 3MF and each piece's STL. It is not an approval to print: every print job from the version needs its own approval.
- **Photos, capture, abandon, the pin and detection are person routes**, like pause (above): a person's own buttons in the capture card, the 3D preview card, the tray and the app's Settings. An agent gets `403 human_only`. Agents never send photos; they abandon with `abandon_design` and read the pin with `get_compute_status`.
- The pin is not a safety setting (`photos-to-cad.md`, "A pinned lower tier"); each change is logged as `compute.pin_changed` with the person and the old and new values.
- Photos are checked from the JPEG header (format, 1600–8192 px on the long edge) and stored as files of role `photo` in the design's project; location fields the app missed are removed before storing.

**Events.** Design events are `AppEvent`s (above) with `design_id` and `project_id` added: `design.needs_photos` (back to `capturing` with `more_photos_needed`, and why), `design.ready_for_intake` (the scan or model is clean), `design.version_built` (a version is ready for review, with its number), `design.approved` (a person approved a version), `design.failed` (with the reason). Progress is not an event: the app gets `design.progress` on its socket (`app-socket.md`), and anyone else polls `GET /v1/designs/{design_id}`.

**As built (P1-18).** The design service publishes each event once its change is committed: `design.needs_photos` when a scan goes back from `reconstructing` or `cleaning` to `capturing` with `more_photos_needed` (title "<name>: more photos needed", `detail` the reason with its code); `design.ready_for_intake` when `cleaning` ends in `intake` ("<name>: the scan is ready", or "the model"); `design.version_built` when `modeling` ends in `review` ("<name>: version <n> is ready for review"); `design.approved` ("<name>: version <n> approved for printing"); `design.failed` ("<name> failed", `detail` the reason). A build that fails back to `intake` or `review`, a design created straight into `intake`, and an abandon publish nothing. They are kept like every event (`GET /v1/notifications`) and never shown as Windows notifications (`notifications.windows` has no design kind). **Open:** `design_id` and `project_id` are not on the `AppEvent` yet: adding them changes two `AppEvent` literals in `services/api/src/assistant/tests` and needs a migration for the kept copy (the `notifications` table has no such columns), both outside P1-18; until then the title names the design.
