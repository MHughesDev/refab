# App socket and the Refab Assistant (draft v0)

The app's live connection to the server on the PC (ADR-0022 "Transport", ADR-0028): the Refab Assistant's chat, the A2UI cards it places, and the in-app events while the app is open (there is no push). Built by M1-14 (chat, cards, Assistant) and M1-10 (events).

The socket **never carries a human-only action or a secret** (`safety-policy.md`, "Human-only actions"). Approve, deny, bed-clear, cancel, Stop Printer, the kill switch, settings changes and secrets are HTTP requests a person's tap makes on a human-only card, straight to the API with the phone's device credential.

## Endpoint
`GET /v1/app/socket`, a WebSocket upgrade (RFC 6455, `Sec-WebSocket-Version: 13`).
- On the **local-network listener** (HTTPS), opened by a paired phone with its device credential, `Authorization: Bearer rfp.…`, like every other `/v1/…` route.
- On the **loopback listener**, opened by the tray with its own credential.
- Only a person may open it. Without a credential the answer is `401`; with an agent grant token (any agent, the Refab Assistant's included) it is `403 human_only` and the attempt is written to the activity log. A credential the listener does not accept (the tray's on the local network, a phone's on loopback) is `401`.
- Removing a phone in the tray closes its sockets at once, with its other connections.

## Framing and limits
- One JSON object per WebSocket **text** message, UTF-8. Every object has a `type`. Binary messages are refused.
- App → server: a message is at most **64 KiB**; a larger one gets an `error` frame with code `too_large`, and the server then ends the socket. `user.text` text is 1–8000 characters; `message_id` is 1–64 of `A-Z a-z 0-9 _ -`.
- Server → app: a message is at most **1 MiB**.
- A frame that does not parse, has an unknown `type`, or breaks a limit gets an `error` frame and is otherwise ignored: it never reaches the conversation or the model. The socket stays open.

## Server → app
| `type` | Fields | When |
|---|---|---|
| `assistant.status` | `available` (bool), `reason?`, `message?` | On connect, and whenever the Assistant's availability changes. `reason` is one of the degraded states below; `message` is one sentence for the person. |
| `assistant.text` | `message_id`, `text` | The Assistant's reply text, one frame per text block. `message_id` is the server's (`asm_…`). |
| `assistant.a2ui` | `payload` | One A2UI v1.0 agent-to-renderer message (`agent_to_renderer.json`), from the Refab catalog (see "Cards"). |
| `user.text` | `message_id`, `text` | A person's message as the conversation stored it, sent to every open socket, so every phone and the tray show the same conversation. The sender gets its own back (same `message_id`). |
| `event` | `event` | Every `AppEvent` the server publishes (`notifications`), as the app's `AppEvent` shape. |
| `design.progress` | `design_id`, `task`, `stage`, `fraction` (0–1), `message?`, `queued` (bool) | A design's worker run in progress (P1; `photos-to-cad.md`), as `get_design`'s `progress`: on each stage change and at most every 2 s per design otherwise, to every open socket. Not stored and not an `AppEvent`; the capture card and the 3D preview card show it. |
| `error` | `code`, `message`, `message_id?` | A refused frame. `code`: `bad_frame`, `too_large`, `human_only` (a frame that tries a human-only action), `not_allowed` (an A2UI message the Assistant does not take). |

## App → server
| `type` | Fields | Meaning |
|---|---|---|
| `user.text` | `message_id`, `text` | The person's chat message. Stored, echoed as `user.text`, and answered by the Assistant. |
| `user.file` | `file_id`, `name` | The person uploaded a file (`POST /v1/files`) and gives it to the Assistant: stored as a user message naming the file's name and ID, then answered. The file must exist on this install (`fil_…`). |
| `a2ui` | `message`, `metadata?` | An A2UI v1.0 renderer-to-agent message (`renderer_to_agent.json`) from an **agent card**. Only `action` (from a card the Assistant placed, by its action name) and `error` are taken. An `action` becomes a short user message naming the action and its context; an `error` becomes a note for the model. |

Refused, with an `error` frame and nothing else happening:
- any other `type`, including anything that names a human-only action (`approve`, `deny`, `bed_clear`, `cancel`, `stop`, `kill_switch`, `settings`, `secret`, …): `human_only`;
- an `a2ui` message that is `callAgentFunction` or `rendererFunctionResponse` (the Assistant exposes no agent functions), names an action the Assistant did not place, or refers anywhere to a human-only function or component (`approveJob`, `denyJob`, `cancelJob`, `stopPrinter`, `engageKillSwitch`, `submitSecret`, `saveSettings`, `dismissProposal`, `ApprovalCard`, `SecureInput`, `SettingsCard`, …): `not_allowed` (`human_only` when it names a human-only function).

An A2UI action's `context` may hold only strings, numbers, booleans and `null`, at most 16 keys.

## The conversation
- **One conversation per install.** Every paired phone and the tray see the same one. Turns run one at a time, in the order the server received them.
- The server stores it in SQLite: each person's message, each model turn (as the model API returned it), each tool result, notes and summaries.
- `GET /v1/assistant/conversation?limit=N` (a person only; `N` 1–200, default 50) → `{messages: [{message_id, role, text, at}]}`: the latest person and Assistant text messages, oldest first, for an app that just opened.
- **Notes.** From each job, settings and kill-switch event the server publishes, the Assistant adds a short note (`kind: title`, with the job and printer IDs). Notes reach the model as a text block at the start of the next person's message, marked as coming from the Refab server, never from the renderer. They never say what a person did on a human-only card beyond what the event itself says.
- **Retention.** Messages older than the Assistant's `retention_days` (configuration.md, "Assistant") are deleted before each turn and when the server starts.
- **Summaries.** When the conversation sent to the model would exceed the **context budget** (60 000 tokens, estimated as 4 characters per token), the server first asks the model, with no tools, for a summary of everything but the last 4 person messages and what followed them. The summary replaces that older part in every later request. Thinking blocks of turns from before a summary or a retention cut are not sent again (the model API refuses them once the history before them changed).

## The agent loop
For each person's message (or card action, or file):
1. Check the Assistant can run (the degraded states below, in that order). If not, send `assistant.status` with the reason and stop; the message stays in the conversation.
2. Send the model the system prompt, the conversation, and as tools **exactly the tool layer's definitions** (`tools::registry()`: name, description, input schema, in registry order), and nothing else.
3. Store the model's turn. Send each text block as `assistant.text`.
4. For each tool call, in order: run it through the tool layer (`tools::call`) **under the install's Assistant grant** (`agent_grants` where `kind = 'assistant'`), which checks the grant, scope, allow-list and kill switch on every call. The result (or the tool's error, marked as an error) is fed back to the model; a result over 50 000 characters is cut, with a marker saying so. From each result the card builder may place cards.
5. Repeat from 2 until the model stops calling tools, or **8 model requests** in this turn (the step limit): then the Assistant says it stopped and the person can ask it to go on.

Before each model request the grant is read again: if the kill switch suspends it mid-turn, the turn stops at once.

The model is never given a secret: the API key travels only in the model API's authentication header, tool results never hold secrets (mcp-tools spec, Behavior), and the socket refuses secret traffic. The model is never told what a person did on a human-only card except through tool results and notes.

## Degraded states
`assistant.status` with `available: false` and a `reason`, checked in this order:

| `reason` | When |
|---|---|
| `not_available` | The install has no Assistant grant, or a person revoked it in the tray; or the model API refused the request as malformed. |
| `suspended_by_kill_switch` | The Assistant's grant is suspended (the kill switch). No turn runs until a person re-enables agents. |
| `no_api_key` | No model API key is set, or the model API refused it (401/403). A person enters it in a secure input: `PUT /v1/secrets/model-api-key` (human-only). |
| `usage_cap_reached` | This month's tokens have reached the monthly cap (below). |
| `model_unreachable` | The model API could not be reached, timed out, or answered 429, 5xx or 529. The message says to try again later. |

The printer chips, the approvals banner, the approval cards, Cancel, Stop and the kill switch work without the Assistant (ADR-0021, ADR-0029; `app-ui.md`).

## Usage meter
- Every model response's usage is counted: input, output, cache-write and cache-read tokens, each as one token, per **calendar month in UTC** (`YYYY-MM`). Summary requests count too.
- Before each model request, if the month's count has reached the cap, the request is not sent (`usage_cap_reached`). A request that starts under the cap may finish over it; the next one is refused. The count starts again at the next month.
- `GET /v1/assistant` (a person only) → `{settings, usage: {month, used_tokens, cap_tokens}, status: {available, reason?}}`.

## Settings
`PATCH /v1/assistant/settings` (a person only; an agent gets `403 human_only`) with any of `model`, `monthly_cap_tokens`, `retention_days` (configuration.md, "Assistant"). Each change is written to the activity log with the person as the actor.

## Cards
The Assistant places A2UI v1.0 cards from the Refab catalog (`apps/mobile/src/a2ui/catalogs/refab-catalog.ts`, catalog ID `https://refab.ai/a2ui/catalogs/refab/v1/catalog.json`). The model never writes A2UI: the server's card builder makes each card from a tool result. Each card is one `createSurface` message with a fresh `surfaceId` (`srf_…`), the Refab catalog, and a component list whose root is the card.

| Tool call and result | Card |
|---|---|
| `request_print` with `status: "awaiting_approval"`: the job (`job.job_id`) is remembered; once the server's `job.awaiting_approval` event for that job names its `approval_request_id` (in either order), the card is placed, once. A result that itself carries `approval_request_id` places it at once. | `ApprovalCard` |
| `request_print` with `status: "started"`, or `get_job` with a job `starting`, `printing` or `paused`, and its `job_id` (top level or in `job`) | `PrintProgress` (the app pins the human-only Cancel to it); with the `printer_id`, also `StopPrinterButton` |
| `get_slice` with a `slice` whose `state` is `done` (P1-10) | `SliceSummary` (from `slice`: time, filament, temperatures, profile) |
| `create_design` with `source: "photos"` and the design `capturing`, or `get_design` with a design `capturing` (P1) | `CaptureCard` (`designId`) |
| `render_preview` with a version (`version.version_id`), or with the scan only (P1) | `DesignPreview` (`designId`, and `designVersionId` for a version). The app pins the human-only `ApproveDesignButton` (`designVersionId`) to it when, by the API, the version is the design's latest, `built`, and the design is in `review` |
| `get_compute_status` (P1) | `ComputeTierCard` (no ID: there is one PC) |
| `get_project` (P1), placed once per project per conversation unless the person asks again | `ProjectCard` (`projectId`) |
| `request_project_change` refused (`human_only`): `ProjectImportCard` (`fileId`) for `action: "import"` with the call's `file_id`, else `ProjectCard` (`projectId`) for the call's `project_id` | `ProjectCard` or `ProjectImportCard` |
| `pick_best_printer` with `candidates: [{printer_id, name, status?, detail?}]` (no such tool in v0) | `PrinterPicker` (action `printer_picked`, context `printerId`) |
| `add_printer` with `printer_id` | `SettingsCard` (`machine_profile`) for that printer |
| `request_settings_change` refused (`settings_change_refused`) with `detail.proposal_id` (ADR-0037, from M1-26) | `SettingsCard` (`section: "proposal"`, `proposalId`, and `printerId` for a printer's layer): the proposal filled in (see "Proposals") |
| `request_settings_change` refused (`settings_change_refused`) without a proposal, for the printer in the error's `detail.printer_id`, else the call's input `printer_id` | `SettingsCard` (`approval_mode` when the refused key is the approval mode or an `auto_approve.*` field, `machine_profile` when it is a `machine.*` or `identity.*` field, else `safety_limits`); none when `detail.where.surfaces` is `["tray"]` (the reply points to the Windows app) |
| `request_settings_change` refused with `detail.secret` `access_code`, for the call's `printer_id` (ADR-0037) | `SecureInput` (`printerId`, `secret: "access_code"`) |

**Human-only cards** (`ApprovalCard`, `SecureInput`, `SettingsCard`, `StopPrinterButton`, `CancelJobButton`, `KillSwitch`, and from P1 `CaptureCard`, `ApproveDesignButton`, `ComputeTierCard`, `ProjectCard`, `ProjectImportCard`) carry only their ID properties, as plain strings matching the catalog's ID pattern, and the identity keys `id` and `component`: no labels, no data model, no metadata, no other value. The app fills them from the API by those IDs. A card whose ID is missing or malformed is not placed. No card refers to a human-only function.

**Proposals (ADR-0037).** M1-26 builds the server side, M1-27 the phone's card.
- The `SettingsCard` gains the section `proposal` and the ID property `proposalId` (`spr_…`); `printerId` stays and is present for a printer's layer. Like every human-only card it carries IDs only: the app reads the proposal by its ID (`GET /v1/settings/proposals/{proposal_id}`, `printers-api.md`), never from the Assistant's message.
- It shows, for each key, its plain name, the value **now** and the value **proposed**, side by side, and a mark on each safety key (`Safety`); then the reason, labelled as the Assistant's words (`The Assistant: "…"`). Each proposed value is in an editable field, so the person can change it before saving. Turning on `auto_approve` shows the standing bed-clear acknowledgment unticked: the person ticks it in the card, and the proposal never carries it.
- `Save` calls `saveSettings` with `{section: "proposal", printerId?, proposalId}`: the app sends the values on screen as one change by the person (`PATCH /v1/settings/{scope}/{id}` with `proposal_id` and the proposal's `base_version`). A `409 version_conflict` reloads the card with the values now and the person decides again. `Not now` calls `dismissProposal` (`POST /v1/settings/proposals/{proposal_id}/dismiss`). Both are renderer-only functions with user activation, like every human-only card's.
- A proposal that is no longer `waiting` shows its outcome in one line (`Saved`, `Not now`, `Replaced by a newer one`, `Expired`) and no buttons.
- The Assistant learns the outcome only from `get_settings` and the settings event's system note, never from the renderer. The socket refuses an `a2ui` message that names `dismissProposal` (or `saveSettings`, as today): `human_only`.

**Photos → CAD and projects (P1).** P1-11 builds the design cards, P1-14 the project cards.
- `CaptureCard`: the scale card step (`Open the scale card`, the check bar's length), the camera with the capture guidance and the two rings, the photo list with remove, and `Done`. Its buttons are renderer-only functions the app runs itself over the person's paired connection (`openScaleCard`, `uploadPhoto`, `removePhoto`, `finishCapture`, calling `jobs-api.md` "Designs"); photos never pass through the socket or the Assistant.
  Their arguments: `openScaleCard` `{paper: "a4" | "letter"}`, `uploadPhoto` `{designId}` (the photo is never an argument: the card takes it from the camera on the person's tap, as `SecureInput` takes the typed secret), `removePhoto` `{designId, fileId}`, `finishCapture` `{designId, scaleBarMm}` (90–110). The print step shows until a design from photos on this install has finished a capture (`GET /v1/designs?state=all`: one whose `capture.scale_bar_mm` is set); the check bar's question always shows.
- `DesignPreview`: an agent card that carries IDs only and shows what the API says: the GLB in 3D (three.js), the key dimensions, the bounding box, the target printer and whether it fits, and for a split each piece apart, numbered, with its size and how the pieces join (the version's `split.joint`); the renders; which version it is. It has no action: the person asks for changes in the chat. The renderer holds it to its ID properties as it does a human-only card (`designId`, and `designVersionId` when it shows a version; a plain string each, nothing else), so an agent cannot put a label or a value in it.
- **Progress.** While a design has a run in progress (`progress` set, or its version `building`), the capture card and the 3D preview card show the stage and fraction from the design, read again every 3 s until the run ends; the socket's `design.progress` frames carry the same values.
- `ApproveDesignButton`: `Approve for printing` calls `approveDesign` (`POST /v1/design-versions/{version_id}/approve`). A design version is approved only here, in the tray, or on the design's page in the app's Projects.
- `ComputeTierCard`: the tier, the GPU, the engine pack and the pin, which the person changes there (`setComputePin`, `PUT /v1/compute/pin`).
- `ProjectCard`: a project's files, versions, print jobs and notes, and the person's own controls: rename, archive, export, delete, and edit or delete a note (`renameProject`, `archiveProject`, `exportProject`, `deleteProject`, `editProjectNote`, `deleteProjectNote`, calling `projects.md` "HTTP API"). `ProjectImportCard`: the `.refab` file's name and size and `Import` (`importProject`).
- None of these functions is ever an agent function. The socket refuses an `a2ui` message that names one (`approveDesign`, `finishCapture`, `uploadPhoto`, `removePhoto`, `setComputePin`, `renameProject`, `archiveProject`, `exportProject`, `deleteProject`, `importProject`, `editProjectNote`, `deleteProjectNote`) or one of these cards: `human_only`.
- **What the Assistant learns.** Nothing from the renderer. The design events (`jobs-api.md`, "Designs": photos needed, ready for intake, version built, approved, failed) and the project events add short system notes to the conversation, as job events do, and the Assistant reads the state with `get_design` and `get_project`.

## The model API key
The user's own key (ADR-0028), a secret named **`model-api-key`** in the server's secret store (DPAPI on the PC). A person sets it through `PUT /v1/secrets/model-api-key` from a secure input card or the tray, and clears it with `DELETE`. The server reads it only to call the model API; it is never logged, never in the conversation, never in a model request body, and never sent on the socket.

The Assistant calls the model API (`https://api.anthropic.com/v1/messages`, the Claude Messages API) over HTTPS with rustls (`ring`) and the operating system's trust store; this and the update check are the server's only outbound traffic (ADR-0028).
