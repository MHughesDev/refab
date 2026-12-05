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
- App → server: a message is at most **64 KiB**; a larger one gets an `error` frame with code `too_large`, and the server then ends the socket: it sends a WebSocket Close with code 1009 (too big), then reads and discards what the app still sends for at most one second before dropping the connection, so the `error` frame is not lost to a TCP reset. `user.text` text is 1–8000 characters; `message_id` is 1–64 of `A-Z a-z 0-9 _ -`.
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
| `design.progress` | `design_id`, `task`, `stage`, `fraction` (0–1), `message?`, `queued` (bool) | A design's worker run in progress (P1; `photos-to-cad.md`), as `get_design`'s `progress`: on each stage change and at most every 2 s per design otherwise, to every open socket. Not stored and not an `AppEvent`; the capture card and the 3D preview card show it. As built (P1-18): the design service publishes each paced frame, in exactly this shape, on the notifier (`Notifier::subscribe_design_progress`); the app socket forwards each one as it comes (`assistant/socket.rs`; a socket that falls behind skips frames). |
| `error` | `code`, `message`, `message_id?` | A refused frame. `code`: `bad_frame`, `too_large`, `human_only` (a frame that tries a human-only action), `not_allowed` (an A2UI message the Assistant does not take). |

## App → server
| `type` | Fields | Meaning |
|---|---|---|
| `user.text` | `message_id`, `text` | The person's chat message. Stored, echoed as `user.text`, and answered by the Assistant. |
| `user.file` | `file_id`, `name` | The person uploaded a file (`POST /v1/files`) and gives it to the Assistant: stored as a user message naming the file's name and ID, then answered. The file must exist on this install (`fil_…`). |
| `a2ui` | `message`, `metadata?` | An A2UI v1.0 renderer-to-agent message (`renderer_to_agent.json`) from an **agent card**. Only `action` (from a card the Assistant placed, by its action name) and `error` are taken. An `action` becomes a short user message naming the action and its context; an `error` becomes a note for the model. |

Refused, with an `error` frame and nothing else happening:
- any other `type`, including anything that names a human-only action (`approve`, `deny`, `bed_clear`, `cancel`, `stop`, `kill_switch`, `settings`, `secret`, …): `human_only`;
- an `a2ui` message that is `callAgentFunction` or `rendererFunctionResponse` (the Assistant exposes no agent functions), names an action the Assistant did not place, or refers anywhere to a human-only function or component (`approveJob`, `denyJob`, `cancelJob`, `stopPrinter`, `engageKillSwitch`, `submitSecret`, `saveSettings`, `dismissProposal`, `checkAssistantConnection`, `ApprovalCard`, `SecureInput`, `SettingsCard`, …): `not_allowed` (`human_only` when it names a human-only function).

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
2. Send the model the system prompt, the conversation, and as tools **exactly the tool layer's definitions** (`tools::registry()`: name, description, input schema, in registry order), and nothing else, through the chosen provider's adapter ("Model providers").
3. Store the model's turn. Send each text block as `assistant.text`.
4. For each tool call, in order: run it through the tool layer (`tools::call`) **under the install's Assistant grant** (`agent_grants` where `kind = 'assistant'`), which checks the grant, scope, allow-list and kill switch on every call. The result (or the tool's error, marked as an error) is fed back to the model; a result over 50 000 characters is cut, with a marker saying so. From each result the card builder may place cards.
5. Repeat from 2 until the model stops calling tools, or **8 model requests** in this turn (the step limit): then the Assistant says it stopped and the person can ask it to go on.

Before each model request the grant is read again: if the kill switch suspends it mid-turn, the turn stops at once. The Assistant's settings and keys are read again too: if a person changed the provider, the address or the model, or the key no longer matches the address, the turn stops at once, before anything is sent, with one line saying the settings changed; the next message uses the new settings.

The model is never given a secret: a model API key travels only in its own provider's authentication header, to the origin it is bound to ("The model API keys"), tool results never hold secrets (mcp-tools spec, Behavior), and the socket refuses secret traffic. The model is never told what a person did on a human-only card except through tool results and notes.

## Degraded states
`assistant.status` with `available: false`, a `reason` and a `message`, checked in this order. The `message` is one sentence in plain words, as listed (the first that applies), shown as is:

| `reason` | When | `message` |
|---|---|---|
| `turned_off` | The provider is `none` (ADR-0038). No model request is made, Check connection included. | `The Assistant is off. Turn it on in Settings, or connect Claude or another agent on your PC.` |
| `not_available` | The install has no Assistant grant, or a person revoked it in the tray; or the model API refused the request as malformed (see the adapters). | `The Assistant isn't available.` / `The model refused the request.` |
| `suspended_by_kill_switch` | The Assistant's grant is suspended (the kill switch). No turn runs until a person re-enables agents. | `Agents are paused by the kill switch.` |
| `no_api_key` | The provider's key is missing, refused or not for this address: Anthropic with no `model-api-key`, or a 401/403; OpenAI-compatible with a 401/403 (with or without a key), or a key stored for another origin than the saved address's ("The model API keys"). A person enters it in Settings → Assistant (`PUT /v1/secrets/…`, human-only). | `Enter your API key in Settings.` / `The address changed. Enter the key for the new address, or remove the key if it needs none.` / `This address needs a key. Enter it in Settings.` |
| `usage_cap_reached` | This month's tokens have reached the monthly cap (below). | `This month's limit is reached.` |
| `tools_unsupported` | The last Check connection of the saved provider, address and model was `no_tool_calls` ("Check connection"). It clears when a later check works, or when the provider, address or model changes. | `This model can't use Refab's tools. Choose another model in Settings.` |
| `model_unreachable` | The model API could not be reached, timed out, redirected, or answered with something that is not a model response or with a status the adapters map here; or the address rules refused the address (`address_not_allowed`). | `Can't reach the model. Try again later.` / `The address has no such model or API. Check it in Settings.` / `Refab uses http only on this PC or your local network. Use https for this address.` |

`assistant.status` also carries `provider` (`anthropic`, `openai_compatible` or `none`), so the app can word its notice. It never carries a key.

The printer chips, the approvals banner, the approval cards, Cancel, Stop and the kill switch work without the Assistant (ADR-0021, ADR-0029; `app-ui.md`). With `turned_off`, the chat says the Assistant is off and points to the Windows app's Phones & agents page, where Claude Code, Claude Desktop or another MCP client is connected (`app-ui.md`, `desktop-app.md`).

## Usage meter
- Every model response's usage is counted: input, output, cache-write and cache-read tokens, each as one token, per **calendar month in UTC** (`YYYY-MM`). Summary requests and Check connection count too.
- **Estimated usage (ADR-0038).** When a response reports no usage, or only part of it (an OpenAI-compatible endpoint without a `usage` block, or with `prompt_tokens` or `completion_tokens` missing or not a non-negative integer), the server estimates the missing count at 4 characters per token, rounded up, as the context budget does: input from the characters of the request body it sent, output from the characters of the reply's text and of its tool calls' names and arguments. A reported count is always used as reported. The month is then marked **estimated** until it ends.
- Before each model request, if the month's count has reached the cap, the request is not sent (`usage_cap_reached`). A request that starts under the cap may finish over it; the next one is refused. The count starts again at the next month.
- The cap applies to reported and estimated tokens alike.
- `GET /v1/assistant` (a person only) → `{settings, keys, usage: {month, used_tokens, cap_tokens, estimated}, status: {available, reason?, message?, provider}, check}`:
  - `settings`: `{provider, base_url, model, monthly_cap_tokens, retention_days, version}`;
  - `keys`: `{model_api_key: {set}, openai_compatible_api_key: {set, origin, matches}}`: `origin` is the origin the key was entered for (`null` with no key), `matches` whether it is the saved address's origin. Never a key or a part of one;
  - `check`: the last Check connection of the saved settings ("Check connection"), or `null`.

## Settings
`PATCH /v1/assistant/settings` (a person only; an agent gets `403 human_only`) with any of `provider`, `base_url`, `model`, `monthly_cap_tokens`, `retention_days` (configuration.md, "Assistant"), and optionally:
- `base_version`: the settings' `version` the person saw; another is `409 version_conflict`, and nothing changes;
- `proposal_id`: the person is saving that proposal (below).

The change is checked as a whole: `422 invalid_value` naming the key, with the address rule's `detail.reason` for `base_url` (`safety-policy.md`, "The Assistant's model (ADR-0038)"). It answers `200` with the same document as `GET /v1/assistant`. Each change is written to the activity log with the person as the actor and the old and new values (the address is not a secret; a key is never in the log).

A change of provider, address or model:
- clears the last Check connection, and with it `tools_unsupported`;
- stops a running turn before its next request ("The agent loop");
- leaves the keys as they are: a key that does not match the new address is not sent ("The model API keys").

**Proposals (ADR-0037, ADR-0038).** An agent may propose `assistant.*` keys with `request_settings_change` and no `printer_id` (the install's settings, `mcp-tools.md`). The proposal's `scope` is `install` and its `base_version` the Assistant settings' `version`; it is held, listed, expired and dismissed like any other (`printers-api.md`, "Proposal"). The card is the `SettingsCard` (`section: "proposal"`, `proposalId`, no `printerId`). The person's `Save` sends `PATCH /v1/assistant/settings` with the values on screen, `base_version` and `proposal_id`. A proposal never carries a key: one that names `model_api_key` or `openai_compatible_api_key` stores nothing and drops the value (`mcp-tools.md`, "A secret is never proposed"), and the reply points to Settings → Assistant. After a `Save` that changed the provider, address or model, the card runs Check connection and shows its outcome. In the `SettingsCard` (`proposal` and `assistant`) `Check connection` is the renderer-only function `checkAssistantConnection` (`POST /v1/assistant/check`), run only from the person's own press, like `saveSettings`; the socket refuses an `a2ui` message that names it (`human_only`).

As built (M1-32):
- **What may be proposed.** The five keys `assistant.provider`, `assistant.base_url`, `assistant.model`, `assistant.monthly_cap_tokens` and `assistant.retention_days`, each of class `safety`. A proposal is all of `changes` or nothing: a call that names any other key beside them (the approval mode, a safety key of the install, an `assistant.*` key that is not one of the five) proposes nothing and answers `settings_change_refused` naming that key. The values are checked as the person's change would be, as a whole and the address rules included; a value that fails answers `settings_change_refused` with `detail.invalid` `invalid_value`, and nothing is proposed (and no card is placed). Only `assistant.base_url` may be proposed as `null`. An `assistant.*` key with a `printer_id` is not a printer's setting: refused, nothing proposed.
- **The proposal.** `scope` `install`, `id` `install`, `base_version` the Assistant settings' `version`, each item's `now` the saved value. The refusal's `detail.where.path` is `settings/assistant?field=<key>` (Settings → Assistant, `surfaces` `["app", "tray"]`), for the five keys and for either model key. The Assistant's proposals are counted apart from the install layer's other proposals: a new one supersedes only the same agent's waiting Assistant proposal, and the limit of 5 waiting applies to each kind.
- **Saving.** `PATCH /v1/assistant/settings` with `proposal_id` saves the change and closes the proposal as `saved` in one transaction; the activity log's `assistant.settings_changed` names the proposal. A proposal that is not `waiting` is `409 proposal_closed`; an unknown one, or one that is not an Assistant proposal, is `404 not_found`; a stale `base_version` is `409 version_conflict` and the proposal stays `waiting`. Nothing changes on any of these. `PATCH /v1/settings/install` never saves an Assistant proposal (`404 not_found`). The Assistant learns the outcome from `GET /v1/settings/proposals/{proposal_id}` read by the person's app only; no system note is added for the Assistant's own settings.
- **Check connection after a save.** On the phone the card's `Save` runs the save and then, when it changed the provider, address or model (and the provider is not `none`), Check connection, both from that one press. The Windows app takes one press per command (`desktop-app.md`, "How the window reaches the server"), so there the card shows `Check connection` after such a save for the person's next press.

## Model providers
`assistant.provider` (ADR-0038) picks one **adapter**. An adapter only translates, both ways, between the server's own form (below) and the provider's wire format: the system prompt, the conversation, the tool layer's definitions, tool calls, tool results, errors and usage. It holds no business logic and decides nothing about tools, scopes or cards; both adapters are given the same request. Cards are placed by the card builder from tool results, so they work with any provider. The server speaks HTTP itself, with the HTTPS client it already has (rustls, `ring`, the operating system's trust store): no vendor SDK and no new dependency.

| Provider | Adapter | Address | Key |
|---|---|---|---|
| `anthropic` (default) | The Claude Messages API ("The Anthropic adapter") | `https://api.anthropic.com/v1/messages`, fixed | `model-api-key`, required |
| `openai_compatible` | Chat Completions with tool calls ("The OpenAI-compatible adapter"): OpenAI, OpenRouter, Together, Groq and other clouds; Ollama, LM Studio, vLLM, llama.cpp's server | `{assistant.base_url}/chat/completions`, under the address rules | `openai-compatible-api-key`, optional, bound to its origin |
| `none` | None: no model request is made (`turned_off`) | — | — |

**The server's own form**, which the conversation stores and both adapters translate: messages with `role` `user` or `assistant`, each a list of content blocks:
- `text` `{text}`;
- `tool_use` `{id, name, input}`, where `input` is a JSON object;
- `tool_result` `{tool_use_id, content, is_error}`, where `content` is text;
- `thinking`: Anthropic's, kept as returned.

A response is `{content, stop_reason, usage: {input_tokens?, output_tokens?, cache_creation_input_tokens?, cache_read_input_tokens?}}`, with `stop_reason` `end_turn`, `tool_use`, `max_tokens` or `refusal`. The loop goes on while a response has `tool_use` blocks, whatever its `stop_reason`.

**Changing provider or model.** The one conversation goes on: the new adapter translates the whole history at the next request. `thinking` blocks are sent only to the provider and model that wrote them, so after a change earlier turns' `thinking` blocks are left out. A summary made through one provider is used by the next.

**Not streamed.** Neither adapter streams in v1 (`stream` is `false` or absent): the Assistant sends whole replies to the app (`assistant.text`), a step's `max_tokens` is small (8 000; 2 000 for a summary), and tool-call streaming is where OpenAI-compatible servers differ most.

**Limits.** 15 s to connect and 300 s for a request (Check connection: 120 s, since a local server may first load the model). A response body over 4 MiB is not read (`bad_response`). Neither adapter follows a redirect (`redirect`), uses a proxy, or keeps cookies.

### The Anthropic adapter
As built by M1-14: `POST https://api.anthropic.com/v1/messages`, the key in `x-api-key`, the server's own form as the body (`model`, `max_tokens`, `system`, `messages`, `tools`), plus automatic prompt caching, effort where the model takes it, and refusal fallbacks. Errors: 401 and 403 are `no_api_key`; 408, 409, 429 and 5xx (529 included), no connection, a timeout, a redirect or an answer that does not parse are `model_unreachable`; any other status is `not_available`. `assistant.base_url` is not used.

**A thinking block from elsewhere (G-09).** A `400` whose error says a `thinking` block does not belong to this conversation (its message names a `thinking` block and its `signature`, or says it does not belong; the message is read for that and never kept or logged) is answered once by sending the same request again with every `thinking` and `redacted_thinking` block left out of the history sent; nothing stored changes. Only a request that holds such a block is sent again. A second failure, or this `400` for a request without one, is the ordinary error (`not_available`). It is sent again at most once per request, so a turn costs at most one extra request for it.

### The OpenAI-compatible adapter
`POST {base_url}/chat/completions` with `Content-Type: application/json`, `Accept: application/json`, `User-Agent: Refab/<version>`, and `Authorization: Bearer <key>` only when `openai-compatible-api-key` is stored and bound to this origin. No other header carries anything of the person's.

**Request: the server's form → Chat Completions.**

| Server's form | Chat Completions |
|---|---|
| `model` | `model`: `assistant.model`, as typed |
| `system` | the first message: `{"role": "system", "content": <system>}` |
| a `user` message's `tool_result` blocks | one message each, in order, before that message's text: `{"role": "tool", "tool_call_id": <tool_use_id>, "content": <content>}`. Chat Completions has no error flag, so an error result's `content` (`is_error: true`) starts with `ERROR: `; a cut result keeps its marker |
| a `user` message's `text` blocks (the person's words, notes, a card action, a file) | `{"role": "user", "content": <the texts joined with a blank line>}`; none when the message holds only tool results |
| an `assistant` message's `text` blocks | `{"role": "assistant", "content": <the texts joined with a blank line>}`, or `null` when there are none |
| an `assistant` message's `tool_use` blocks | that message's `tool_calls`: `[{"id": <id>, "type": "function", "function": {"name": <name>, "arguments": <input as a JSON string>}}]`, in order |
| an `assistant` message's `thinking` blocks | left out |
| `tools`: the tool layer's, in registry order | `tools`: `[{"type": "function", "function": {"name", "description", "parameters": <input_schema>}}]`; left out when there are none (a summary) |
| `max_tokens` | `max_tokens`. An endpoint that answers `400` naming `max_tokens` gets the same request once more with `max_completion_tokens` instead; the server remembers that for this origin and model until the settings change |
| — | `"stream": false` |

**Not used:** prompt caching, thinking and reasoning settings, effort, refusal fallbacks, `tool_choice` (the endpoint's default, `auto`, applies), `parallel_tool_calls`, `temperature`, `top_p`, `stop`, `n` (one choice), `response_format`, `seed`, `logprobs`, `user`, `stream_options`, images and files, and the older `functions` and `function_call`. A response field not listed below is ignored.

**Response: Chat Completions → the server's form.** Only `choices[0]` is read.

| Chat Completions | Server's form |
|---|---|
| `choices[0].message.content`: a string, `null`, or a list of parts whose `text` parts are joined | one `text` block, when not empty after trimming |
| `choices[0].message.tool_calls[]` | one `tool_use` block each, in order: `id` (an empty or missing one gets `call_<n>`, unique in the turn), `name` (`function.name`), `input` (`function.arguments` parsed as JSON; an object sent in place of the string, as Ollama does, is taken as is; an empty string is `{}`) |
| `choices[0].message.reasoning_content`, `reasoning` | ignored: never stored, shown or sent back |
| `choices[0].finish_reason` | `stop_reason`: `stop` → `end_turn`, `tool_calls` → `tool_use`, `length` → `max_tokens`, `content_filter` → `refusal`; anything else, or none, → `tool_use` when there are tool calls, else `end_turn` |
| `usage.prompt_tokens` | `input_tokens`. It already includes cached tokens, so `prompt_tokens_details.cached_tokens` is not added again |
| `usage.completion_tokens` | `output_tokens` (reasoning tokens included, as reported) |
| no `usage`, or a count missing | the missing count is estimated ("Usage meter"); `total_tokens` alone is counted as input |
| — | `cache_creation_input_tokens`, `cache_read_input_tokens`: none |

**A malformed tool call** (no `function.name`, or `arguments` that do not parse as JSON or parse to something other than an object) is never run. It is stored as a `tool_use` with the name as given (else `unknown`) and `input` `{}`, and its result, fed back to the model like any tool error, is `ERROR: The tool call could not be read (its arguments are not a JSON object). Nothing was run.` It counts as a step. A call to a name the tool layer does not have gets the tool layer's own error, as with any provider.

**Not a model response:** no `choices`, a `choices[0]` without `message`, a body that is not JSON, or a `200` body holding an `error` object. That is `bad_response` (`model_unreachable`), and nothing is stored as a model turn.

**Errors.** By HTTP status. The body is read up to 64 KiB, and only its `error.type` or `error.code` is kept (at most 64 of `A-Z a-z 0-9 _ . -`). Its message is never logged or stored: some providers echo part of the key in it.

| Status or failure | Reason |
|---|---|
| 401, 403 | `no_api_key` (`This address needs a key.` when none was sent) |
| 400 (other than the `max_tokens` retry), 413, 422, and any other 4xx not listed | `not_available` (the request was refused) |
| 404 | `model_unreachable` (`The address has no such model or API.`) |
| 3xx | `model_unreachable` (`redirect`; never followed) |
| 408, 409, 429, 5xx | `model_unreachable` |
| no connection, a DNS or TLS failure, a timeout | `model_unreachable` |
| an address the address rules refuse | `model_unreachable` (`address_not_allowed`); nothing is sent |

**List of models.** For the settings forms only: `GET /v1/assistant/models` (a person only) asks `GET {base_url}/models` under the same address rules and key binding, and answers `200 {models: [id]}`: at most 200 IDs from `data[].id` that fit `assistant.model`'s pattern, in the endpoint's order. A failure is `502 model_unreachable` with Check connection's `detail`. The IDs are suggestions: the server never picks one, and no agent reaches this route. Under another provider it is `409 not_openai_compatible`.

## Check connection
`POST /v1/assistant/check`, a person only (an agent gets `403 human_only`), from Settings → Assistant on the phone and in the Windows app, and from the `SettingsCard` after a save. No body: it checks the **saved** provider, address, model and key.
- Refused under `none` (`409 turned_off`) and at the cap (`409 usage_cap_reached`).
- At most one runs at a time (`409 check_running`), and at most 6 a minute (`429 rate_limited`).
- It does not touch the conversation, runs no tool of the tool layer and needs no grant, so it also works while the kill switch is on.

**The request.** Through the provider's adapter: the system prompt `This is a connection test. Call the tool refab_connection_check once, with {"ok": true}.`, one user message `Run the connection test.`, `max_tokens` 1024, and one test tool, nothing else:

```json
{
  "name": "refab_connection_check",
  "description": "Reports that tool calls work. Call it once with {\"ok\": true}.",
  "input_schema": {
    "type": "object",
    "properties": {"ok": {"type": "boolean"}},
    "required": ["ok"],
    "additionalProperties": false
  }
}
```

The call is never run; only its arguments are read. Its usage counts toward the month.

**The four outcomes.** `200 {outcome, detail?, message, at, provider, base_url, model}`, the first that applies:

| `outcome` | When | `detail` | `message` |
|---|---|---|---|
| `works` | A response holds a tool call named `refab_connection_check` whose arguments are a JSON object. A model that answers in text first gets one more try with the same request; either try working is `works`. | — | `Works. The model can use Refab's tools.` |
| `no_tool_calls` | Reached, but no try held that call: only text (`no_tool_call`); a malformed call or another name (`bad_tool_call`); or the endpoint refused `tools` (a `400` or `422` with tools, then a `2xx` for the same request without them: `tools_refused`). The Assistant then reports `tools_unsupported` until a later check works or the settings change. | `no_tool_call`, `bad_tool_call`, `tools_refused` | `Reached, but this model can't use tools. Choose a model that supports tool calling.` |
| `key_refused` | A 401 or 403. | `unauthorized`; `no_key` when none was sent | `The key was refused.` / `This address needs a key.` |
| `unreachable` | Anything else: an address the address rules refuse, a DNS, connection or TLS failure, a timeout, a redirect, 404, 429, 5xx, another 4xx, or an answer that is not a model response. | `address_not_allowed`, `dns`, `connect`, `tls`, `timeout`, `redirect`, `not_found`, `rate_limited`, `server_error`, `rejected`, `bad_response` | `Can't reach the address.`, and one line for the `detail`: `Refab uses http only on this PC or your local network.`, `The name wasn't found.`, `Nothing answered.`, `This PC doesn't trust its certificate.`, `It took too long.`, `It redirected, and Refab doesn't follow.`, `It has no such model or API.`, `It's busy. Try again later.`, `It had an error.`, `It refused the request.`, `Its answer wasn't a model's.` |

The latest result is kept with the settings it checked, shown in Settings and in `GET /v1/assistant`'s `check`, and written to the activity log (`assistant.checked`, with the outcome and detail; never a key or a response body).

**Tests** (`refab-api`, against recorded responses from Ollama, LM Studio, vLLM and an OpenAI-style cloud; no network in CI): `openai_adapter_maps_request` and `openai_adapter_maps_response` (every row of both tables); `openai_malformed_tool_call_fed_back_as_error`; `openai_missing_usage_estimated_and_month_marked`; `openai_errors_map_to_reasons` (every row); `check_connection_four_outcomes`; `turned_off_makes_no_request`; `settings_change_stops_running_turn`; and the safety tests in `safety-policy.md`, "The Assistant's model (ADR-0038)".

## Cards
The Assistant places A2UI v1.0 cards from the Refab catalog (`apps/mobile/src/a2ui/catalogs/refab-catalog.ts`, catalog ID `https://refab.ai/a2ui/catalogs/refab/v1/catalog.json`). The model never writes A2UI: the server's card builder makes each card from a tool result. Each card is one `createSurface` message with a fresh `surfaceId` (`srf_…`), the Refab catalog, and a component list whose root is the card.

| Tool call and result | Card |
|---|---|
| `request_print` with `status: "awaiting_approval"`: the job (`job.job_id`) is remembered; once the server's `job.awaiting_approval` event for that job names its `approval_request_id` (in either order), the card is placed, once. A result that itself carries `approval_request_id` places it at once. | `ApprovalCard` |
| A tool result whose job is `awaiting_bed_clear` (G-09): `request_print` (its `job.state`; its `status` is `awaiting_approval`) or `get_job` (`state`, top level or in `job`), with the job's `job_id`. Placed once per job per conversation; a `request_print` result for such a job remembers no approval card, since the job was already approved | `BedClearCard` (`jobId`) |
| `request_print` with `status: "started"`, or `get_job` with a job `starting`, `printing` or `paused`, and its `job_id` (top level or in `job`) | `PrintProgress` (the app pins the human-only Cancel to it); with the `printer_id`, also `StopPrinterButton` |
| `get_slice` with a `slice` whose `state` is `done` (P1-10), with its `print_time_s` and `filament_g`. `slice` itself places none: it answers only `{job}`, while the job is still slicing | `SliceSummary`: `title` the job's `name`, `printTimeSeconds` and `filamentGrams` from the slice, and `material` the slice's material and quality (`PLA, standard`). The catalog's card has no field for the temperatures or the profile; `printerName` is the job's printer's display name, which the Assistant looks up for the card (`get_slice`'s result gives only its `printer_id`) |
| `create_design` with `source: "photos"` and the design `capturing`, or `get_design` with a design `capturing` (P1) | `CaptureCard` (`designId`) |
| `render_preview` with a version (`version.version_id`), or with the scan only (P1) | `DesignPreview` (`designId`, and `designVersionId` for a version). The app pins the human-only `ApproveDesignButton` (`designVersionId`) to it when, by the API, the version is the design's latest, `built`, and the design is in `review` |
| `get_compute_status` (P1) | `ComputeTierCard` (no ID: there is one PC) |
| `get_project` (P1), placed once per project per conversation unless the person asks again | `ProjectCard` (`projectId`) |
| `request_project_change` refused (`human_only`): `ProjectImportCard` (`fileId`) for `action: "import"` with the call's `file_id`, else `ProjectCard` (`projectId`) for the call's `project_id` | `ProjectCard` or `ProjectImportCard` |
| `pick_best_printer` with `candidates` (M2-05; `mcp-tools.md`, "Queue and routing in the tools (M2)"): each eligible candidate becomes `{printer_id, name, status?, detail?}` with `detail` its jobs ahead in words; none when no candidate is eligible | `PrinterPicker` (action `printer_picked`, context `printerId`) |
| `add_printer` with `printer_id` | `SettingsCard` (`machine_profile`) for that printer |
| `request_settings_change` refused (`settings_change_refused`) with `detail.proposal_id` (ADR-0037, from M1-26) | `SettingsCard` (`section: "proposal"`, `proposalId`, and `printerId` for a printer's layer): the proposal filled in (see "Proposals") |
| `request_settings_change` refused (`settings_change_refused`) without a proposal, for the printer in the error's `detail.printer_id`, else the call's input `printer_id` | `SettingsCard` (`approval_mode` when the refused key is the approval mode or an `auto_approve.*` field, `machine_profile` when it is a `machine.*` or `identity.*` field, else `safety_limits`); none when `detail.where.surfaces` is `["tray"]` (the reply points to the Windows app), and none when `detail.invalid` is set (the value fails the setting's own check, `mcp-tools.md`) |
| `request_settings_change` refused with `detail.secret` `access_code`, for the call's `printer_id` (ADR-0037) | `SecureInput` (`printerId`, `secret: "access_code"`); none without a `printer_id`. Any other secret places no card. From M2 the access code of a network printer is its API key: the card sends it with `PUT /v1/printers/{printer_id}/access-code` (`printers-api.md`) |
| `request_settings_change` with `assistant.*` keys, refused with a `detail.proposal_id` (ADR-0038) | `SettingsCard` (`section: "proposal"`, `proposalId`, no `printerId`; see "Settings") |
| `request_settings_change` refused for an `assistant.*` key without a proposal and without `detail.invalid`, and without a `printer_id` (ADR-0038) | `SettingsCard` (`section: "assistant"`, no ID property at all: there is one Assistant): Settings → Assistant in a card, the same form as the phone's (`app-ui.md`), with `Check connection`. Its keys show only whether each is set, and `Enter in Settings` opens Settings → Assistant: no key is typed in the card |
| `request_settings_change` refused with `detail.secret` `model_api_key` or `openai_compatible_api_key` (ADR-0038) | None: the reply points to Settings → Assistant |

**The `approval_mode` section from M2** (M2-06; `app-ui.md`, "Per-printer settings (M2)"): it reads the printer's settings document and shows the mode, every auto-approve limit, the acknowledgment (its person, its day and when it ends) and the PC's tick read-only. Turning auto-approve on, or `Renew`, shows the acknowledgment unticked and `Save` waits for the person's tick; `saveSettings` `{section: "approval_mode", printerId}` sends the mode, the limits and the acknowledgment as one change by the person. Nothing an agent sends fills it, and no proposal carries the acknowledgment.

**Human-only cards** (`ApprovalCard`, `SecureInput`, `SettingsCard`, `StopPrinterButton`, `CancelJobButton`, `KillSwitch`, from P1 `CaptureCard`, `ApproveDesignButton`, `ComputeTierCard`, `ProjectCard`, `ProjectImportCard`, and from G-09 `BedClearCard`) carry only their ID properties, as plain strings matching the catalog's ID pattern, and the identity keys `id` and `component`: no labels, no data model, no metadata, no other value. The app fills them from the API by those IDs. A card whose ID is missing or malformed is not placed. No card refers to a human-only function.

**Bed-clear in the chat (G-09; ADR-0015).** `BedClearCard` takes only `jobId`. The app reads the job by its ID (`GET /v1/jobs/{job_id}`) and shows its name and printer, `Check the bed before it starts`, the tick `The bed is clear` (unticked) and `Confirm and start`, which waits for the tick and calls the human-only function `confirmBedClear` `{jobId}`: `POST /v1/jobs/{job_id}/bed-clear` `{confirmed: true}` (`jobs-api.md`), from the person's own press, never from the Assistant. A job that is no longer `awaiting_bed_clear` shows its state in words and no button; a `409 not_awaiting_bed_clear` reloads the card. The socket refuses an `a2ui` message that names `confirmBedClear` (`human_only`), as for every human-only function. The in-app event `job.awaiting_bed_clear` keeps its own prompt above the chat; both send the same request.

**Proposals (ADR-0037).** M1-26 builds the server side, M1-27 the phone's card.
- The `SettingsCard` gains the section `proposal` and the ID property `proposalId` (`spr_…`); `printerId` stays and is present for a printer's layer. Like every human-only card it carries IDs only: the app reads the proposal by its ID (`GET /v1/settings/proposals/{proposal_id}`, `printers-api.md`), never from the Assistant's message.
- It shows, for each key, its plain name, the value **now** and the value **proposed**, side by side, and a mark on each safety key (`Safety`); then the reason, labelled as the Assistant's words (`The Assistant: "…"`). Each proposed value is in an editable field, so the person can change it before saving. Turning on `auto_approve` shows the standing bed-clear acknowledgment unticked: the person ticks it in the card, and the proposal never carries it.
- `Save` calls `saveSettings` with `{section: "proposal", printerId?, proposalId}`: the app sends the values on screen as one change by the person (`PATCH /v1/settings/{scope}/{id}` with `proposal_id` and the proposal's `base_version`). A `409 version_conflict` reloads the card with the values now and the person decides again. `Not now` calls `dismissProposal` (`POST /v1/settings/proposals/{proposal_id}/dismiss`). Both are renderer-only functions with user activation, like every human-only card's.
- A proposal that is no longer `waiting` shows its outcome in one line (`Saved`, `Not now`, `Replaced by a newer one`, `Expired`) and no buttons.
- The Assistant learns the outcome only from `get_settings` and the settings event's system note, never from the renderer. The socket refuses an `a2ui` message that names `dismissProposal` (or `saveSettings`, as today): `human_only`.

**The Assistant's settings (ADR-0038; M1-32).** The catalog's `SettingsCard` takes the section `assistant`, with no ID property: a card with `printerId` or `proposalId` in that section is not placed, and the renderer refuses it. It reads `GET /v1/assistant` and shows the form of Settings → Assistant (`app-ui.md`): the provider, the address (OpenAI-compatible), the model, the monthly limit and this month's use (and whether it is estimated), how long the chat is kept, whether each key is set, the last check, `Check connection` (not under `Off`), `Enter in Settings` and `Save`. `Save` calls `saveSettings` `{section: "assistant"}`: the app sends only the keys that changed, with `base_version` (`PATCH /v1/assistant/settings`). `checkAssistantConnection` takes `{}`. A proposal whose keys are the Assistant's (`assistant.*`) is saved by the proposal card with `PATCH /v1/assistant/settings` and its `proposal_id` (see "Settings"), and its `409 version_conflict` reloads the values now from `GET /v1/assistant`. Both functions are renderer-only, with user activation, and in the server's `HUMAN_ONLY_FUNCTIONS`, which `human_only_lists_match_the_app_catalog` holds equal to the catalog's.

**Photos → CAD and projects (P1).** P1-11 builds the design cards; P1-17 the project cards and the compute tier card on the phone (P1-14 built the Projects screens they join).
- `CaptureCard`: the scale card step (`Open the scale card`, the check bar's length), the camera with the capture guidance and the two rings, the photo list with remove, and `Done`. Its buttons are renderer-only functions the app runs itself over the person's paired connection (`openScaleCard`, `uploadPhoto`, `removePhoto`, `finishCapture`, calling `jobs-api.md` "Designs"); photos never pass through the socket or the Assistant.
  Their arguments: `openScaleCard` `{paper: "a4" | "letter"}`, `uploadPhoto` `{designId}` (the photo is never an argument: the card takes it from the camera on the person's tap, as `SecureInput` takes the typed secret), `removePhoto` `{designId, fileId}`, `finishCapture` `{designId, scaleBarMm}` (90–110). The print step shows until a design from photos on this install has finished a capture (`GET /v1/designs?state=all`: one whose `capture.scale_bar_mm` is set); the check bar's question always shows.
- `DesignPreview`: an agent card that carries IDs only and shows what the API says: the GLB in 3D (three.js), the key dimensions, the bounding box, the target printer and whether it fits, and for a split each piece apart, numbered, with its size and how the pieces join (the version's `split.joint`); the renders; which version it is. It has no action: the person asks for changes in the chat. The renderer holds it to its ID properties as it does a human-only card (`designId`, and `designVersionId` when it shows a version; a plain string each, nothing else), so an agent cannot put a label or a value in it.
- **Progress.** While a design has a run in progress (`progress` set, or its version `building`), the capture card and the 3D preview card show the stage and fraction from the design, read again every 3 s until the run ends; the socket's `design.progress` frames carry the same values. The app hands each frame to the open cards of that design at once (a card that was not reading again starts to), so they move without waiting for the next read; the 3 s read stays, for a socket that is closed or a frame that is lost.
- `ApproveDesignButton`: `Approve for printing` calls `approveDesign` (`POST /v1/design-versions/{version_id}/approve`). A design version is approved only here, in the tray, or on the design's page in the app's Projects. When the design is in `review` with `state_reason` `reapproval_needed` (`photos-to-cad.md`, "Approval of a design version"), the button and the 3D preview card say so plainly above the button, in the app's own words and not the server's message: `Needs your approval again`, and that the design's files changed after it was approved (or it was approved before an update), so it must be checked and approved again before it can be printed, and that a file changed on purpose needs a new version instead (approving again records only the build's own hashes, so a changed file stays unprintable). The button stays the same human-only `Approve for printing`; the words are no action, and no agent can approve.
- `ComputeTierCard` (no ID property): what `GET /v1/compute` says: the tier in words (and while `detecting`, that the PC is checking, read again every 3 s), the GPU's name and memory, the engine pack (its version, or that it is not added), the pin, and the firewall in one line (`firewall`: `Windows Firewall lets phones in on your private network.`; `Windows Firewall's rule for phones is missing, so phones may not connect. Fix it in the Refab app on the PC: Home › This PC.`; `unknown` shows nothing; read-only, nothing here changes the firewall). The pin's choices are `No limit` (`null`) and each tier below the detected one (`Other graphics` below `cuda`, `Processor only` below `cuda` or `other_gpu`), and the pin in force even when it is not below; tapping one sets it (`setComputePin` `{tier}`, `PUT /v1/compute/pin`). `Detect again` asks the PC to look at its graphics again (`detectCompute` `{}`, `POST /v1/compute/detect`). The app places the same card in Settings (`app-ui.md`).
- `ProjectCard`: a project read by its ID (`GET /v1/projects/{project_id}`): its name, state and size, its designs and their versions, its files by role (named as on the Projects page, `app-ui.md`), its print jobs and its notes; and the person's own controls, each a renderer-only function with user activation calling `projects.md` "HTTP API":
  - `Rename` opens a field with the name; `Save` sends the name typed there (`renameProject` `{projectId}`, `PATCH` with `{name}`, 1–64 characters).
  - `Archive`, or `Unarchive` for an archived project (`archiveProject` `{projectId, archived}`, `PATCH` with `{status}`).
  - `Export` (`exportProject` `{projectId}`): the `.refab` file is downloaded over the paired, pinned connection (`GET …/export`) into a file in the app's own cache folder on the phone (at most 4 GiB, streamed, never held in memory or sent anywhere else), then Android's share sheet opens with it; the person chooses where it goes. Each export replaces the last one in that folder.
  - `Delete` first asks, naming what goes: the project's name and what it holds (its designs, files and notes, by count), that finished print jobs keep their history, and that it cannot be undone. Only `Delete for good` sends it (`deleteProject` `{projectId}`, `DELETE`); `Keep it` closes the question. `409 project_in_use` is said in words.
  - Each note: `Edit` opens a field with its text; `Save` sends the text typed there (`editProjectNote` `{projectId, noteId}`, `PATCH …/notes/{note_id}`, 1–1000 characters; the line under the field says notes are not for passwords or codes). `Delete` asks once (`Delete this note?`), then `Delete` sends it (`deleteProjectNote` `{projectId, noteId}`, `DELETE …/notes/{note_id}`).
  - A name or a note's text is typed by the person in the card: like a secret in `SecureInput`, it is never an argument an agent message could carry.
- `ProjectImportCard`: the uploaded file's name and size (`GET /v1/files/{file_id}`) and `Import` (`importProject` `{fileId}`, `POST /v1/projects/import` with `{file_id}`); then the new project's name, or the server's reason it was refused (`422 bad_project`) and that nothing was imported.
- None of these functions is ever an agent function. The socket refuses an `a2ui` message that names one (`approveDesign`, `finishCapture`, `uploadPhoto`, `removePhoto`, `setComputePin`, `detectCompute`, `renameProject`, `archiveProject`, `exportProject`, `deleteProject`, `importProject`, `editProjectNote`, `deleteProjectNote`) or one of these cards: `human_only`.
- **What the Assistant learns.** Nothing from the renderer. The design events (`jobs-api.md`, "Designs": photos needed, ready for intake, version built, approved, failed) and the project events add short system notes to the conversation, as job events do, and the Assistant reads the state with `get_design` and `get_project`.

## The model API keys
The person's own keys (ADR-0028, ADR-0038), secrets in the server's secret store (DPAPI on the PC), each used only by its own provider:
- **`model-api-key`**: Anthropic's. Sent only to `https://api.anthropic.com`, in `x-api-key`.
- **`openai-compatible-api-key`**: optional, since a local server usually needs none. Stored with the **origin** it was entered for (scheme, host, port) and sent only there, in `Authorization: Bearer` (`safety-policy.md`, "The Assistant's model (ADR-0038)").

A person sets a key through `PUT /v1/secrets/{name}` from the secure field in Settings → Assistant, on the phone or in the Windows app, and clears it with `DELETE`. Both are human-only and logged (`secret.set`, `secret.removed`, never the value). `GET /v1/secrets` lists both with `{set}`.
- `PUT /v1/secrets/openai-compatible-api-key` takes `{value, origin}`. `origin` must be the origin of the saved `assistant.base_url` (`409 origin_changed` otherwise; `409 no_base_url` when there is none), so the person always enters a key for the address on their screen.
- A key is never entered or proposed from the chat: no card asks for one, and `request_settings_change` drops a key's value ("Settings").
- When the saved address's origin is not the key's, the key is not sent, and the Assistant reports `no_api_key` until the person enters a key for the new origin, or removes the key because the new address needs none.

The server reads a key only to call its provider. It is never logged, never in the conversation, never in a model request body, and never sent on the socket.

The Assistant's model requests (to Anthropic, or to the OpenAI-compatible address the person chose) and the update check are the server's only outbound traffic (ADR-0028, ADR-0038). None of it makes the server listen anywhere new.
