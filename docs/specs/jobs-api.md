# Jobs, approvals and the kill switch: HTTP API (draft v0)

The routes the app and the tray use for print jobs, approval requests, the kill switch and in-app notifications (M1-10). They call the same application services as the agent tools (`services/api › jobs`, ADR-0012, ADR-0021); a route holds no rule of its own. The job states and their rules are in `job-lifecycle.md`; the checks are the server policy in `safety-policy.md` ("Server policy (layer 1)").

Every route is under `/v1/…`, needs a credential (`safety-policy.md`, "Phone pairing and agent credentials") and is served on both listeners. Errors are `{"error": {"code", "message", …}}`. **Human-only** routes answer an agent credential `403 human_only` before reading the body, and log the attempt; a removed phone's credential is refused (`401`), and the service checks the person again with the policy, so a phone removed while its request is in flight gets `403 phone_removed`.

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

**Event** (`AppEvent`): `{event_id, at, kind, title, detail?, job_id?, printer_id?, approval_request_id?}`. `kind` is one of `job.awaiting_approval`, `job.awaiting_bed_clear`, `job.started`, `job.completed`, `job.failed` (also not delivered), `job.cancelled`, `job.needs_attention` (a fault pause, with the reason), `printer.changed`, `settings.changed` (also the kill switch released), `kill_switch.engaged`. Events never carry a secret, and never tell an agent what a person did.

## Jobs
| Route | Who | Body | Answer |
|---|---|---|---|
| `GET /v1/jobs?printer_id=&active_only=&limit=` | `view` | | `200 {jobs: [job]}`, newest first; `limit` 1–200, default 50 |
| `GET /v1/jobs/{job_id}` | `view` | | `200 {job}` |
| `POST /v1/jobs` | `prepare` | `{printer_id, file_id, name?}` | `201 {job}`: `ready` for G-code; a model file gives `failed` ("slicing arrives later") in M1 |
| `POST /v1/jobs/{job_id}/request-print` | `print` | `{}` | `200 {job}`: `awaiting_approval` (with `approval`), `queued`, or later; a refusal is `403` with the policy's code (`suspended_by_kill_switch`, `over_cap`, …) and the job stays `ready` |
| `POST /v1/jobs/{job_id}/approve` | human-only | `{approval_request_id, bed_clear_confirmed}` | `200 {job}` (`queued`); `409 approval_not_pending` if that request is not the job's pending one |
| `POST /v1/jobs/{job_id}/deny` | human-only | `{approval_request_id}` | `200 {job}` (`cancelled`, reason "denied") |
| `POST /v1/jobs/{job_id}/bed-clear` | human-only | `{confirmed: true}` | `200 {job}`; `409 not_awaiting_bed_clear` unless the job is `awaiting_bed_clear` |
| `POST /v1/jobs/{job_id}/cancel` | human-only | `{}` or none | `200 {job}` (`cancelled`); `409 job_final` for a final job. Agents cancel with `cancel_job` (`control`) |
| `POST /v1/jobs/{job_id}/resume` | human-only | `{}` or none | `202 {job}`: `job.resume` sent; after a fault pause it carries a `human` approval token (gate rule 8) |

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

## Notifications
| Route | Who | Answer |
|---|---|---|
| `GET /v1/notifications?after=<event_id>` | `view` | `200 {events: [event]}`: the last 200 events, oldest first; with `after`, only those after it (an unknown `after` gives all 200) |

While the app is open it gets the same events live on its socket (`GET /v1/app/socket`, M1-14). On the PC, the server sends the tray a `notification` message (`supervision-channel.md`) for the events `notifications.windows` lists, outside the printer's quiet hours with `no_notifications`.
