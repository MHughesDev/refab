# Agent-first app: the Refab Assistant and outside agents share one tool layer

## Status
Accepted (2026-12-02). Owner's product decision. Amended by ADR-0029 (the app's layout: a minimal UI around the chat) and ADR-0038 (the person chooses the Assistant's model provider).

## Context and Problem Statement
The owner decided that the Android app has no manual workflows. Scanning, designing, slicing, choosing a printer and printing all happen by talking to Refab's own agent, the **Refab Assistant**, in a chat with rich cards. Outside agents (Claude, ChatGPT, any MCP client) remain a second way in. Both must follow exactly the same rules, and the human safety controls must never pass through any agent.

## Decision Drivers
- D1 safety: no agent, including our own, has powers an outside agent lacks; human controls stay out of agent reach
- D4 modifiability: one tool definition, many adapters
- ADR-0012: no business logic in adapters
- Cost: every Assistant turn is model usage on our bill

## Considered Options
- One tool layer in the application services; the MCP server and the Assistant are both thin adapters over it
- The Assistant calls our own hosted MCP server over HTTP like any other client
- The Assistant gets its own richer internal API

## Decision Outcome
Chosen option: **one tool layer, two thin adapters**.

- **Tool layer** (`services/api › tools`): each tool is defined once, with its name, input and output schema, required scope, and the one application-service call it makes. The MCP server exposes it over Streamable HTTP. The Assistant hands the same definitions to the model through the Claude API (Claude by default) and runs the calls in-process. Not: the Assistant calling our MCP endpoint over the network. That adds a hop and a token exchange for no gain, though it stays possible because the definitions are identical.
- **The Assistant is an agent like any other.** It acts under an agent grant created for each account, with default scopes `view, design, prepare, print, control` (never `raw_gcode`). The user edits that grant like any other. It is subject to the approval mode (ADR-0023), the kill switch and the activity log. It cannot approve, confirm a bed is clear, enter or read a secret, or change a safety or permission setting.
- **Human-only controls, never through any agent.** These include:
  - approve and deny; cancel; Stop Printer; the kill switch;
  - safety and permission settings, including the approval mode;
  - printer access codes, pairing and other secrets;
  - account and subscription.

  They render as cards in the chat (ADR-0022), but a tap goes straight from the app to the HTTP API as a human action with the user's session. Settings and secrets can also be changed on refab.ai pages. A glanceable printer status strip is plain UI.
- **When information is missing** (dimensions, material, printer, orientation), the Assistant asks in chat. That is ordinary conversation, not a safety control.
- **Cost:** every Assistant conversation is billed model usage. It is metered per account, counted against processing credits, capped per month, and shown to the user. Long conversations are summarised server-side to bound context. Pricing must cover it (architecture risk table).

### Consequences
- Good: Agents inside and outside the app obey one rule set. A tool added once appears in both.
- Good: The app becomes simpler: one chat surface, a card catalog and a few plain screens.
- Bad: The app is unusable for printing when the model provider is down. Mitigation: the status strip, the approval cards and Stop work without the model, and a degraded-mode notice explains the rest.
- Bad: Model cost scales with conversation, not only with jobs. Credits and caps are mandatory before launch.
