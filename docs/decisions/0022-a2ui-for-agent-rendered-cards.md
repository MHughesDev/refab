# A2UI v1.0 for the cards in the Assistant chat, with human-only cards outside the agent's reach

## Status
Accepted (2026-12-02). Owner's direction: the agent interface uses Google's A2UI as part of the chat protocol.

## Context and Problem Statement
The Assistant must show rich, native cards in the chat: camera capture, 3D preview, printer picker, approval, progress, secure input. The cards must be declarative data, never code from a model, and an agent must never be able to press a human-only button or read a secret typed into a card.

## Decision Drivers
- D1/D3: an agent may place a card but never act as the human; secrets never reach the model
- Native rendering in React Native (ADR-0014)
- An open, versioned protocol rather than our own card format

## Considered Options
- A2UI v1.0 with our own React Native renderer and a Refab component catalog
- A2UI rendered by the official React (DOM) renderer inside a WebView
- Our own JSON card format
- Rewrite the app in Flutter to use the official Flutter renderer

## Decision Outcome
Chosen option: **A2UI v1.0 with a React Native renderer we write, the A2UI basic catalog, and a Refab catalog**.
- **Licence:** A2UI (github.com/google/A2UI, spec v1.0 current as of 2026-12-02) is Apache-2.0, which is allowed in the app (ADR-0013).
- **No official React Native renderer exists**, so `apps/mobile` contains a renderer that implements the v1.0 message handling and data model and passes the A2UI conformance suite. It reuses A2UI's TypeScript core packages where they run on React Native, and implements the rest.
- **Transport:** A2UI envelopes travel on the app's existing WebSocket to the API (the bidirectional streaming pattern of the A2UI spec), beside chat text. Only the Assistant produces A2UI. Outside MCP agents get structured tool results with text, preview images and refab.ai links. Embedding A2UI in MCP results, via A2UI's MCP catalog, is a later option.
- **Refab catalog, two kinds of components:**
  - **Agent cards:** camera capture, 3D preview, printer picker, slice summary, progress, choice lists. Their actions are A2UI agent `event` actions sent back to the Assistant.
  - **Human-only cards:** approval (Approve/Deny), bed-clear, cancel, Stop Printer, kill switch, secure input (access codes), settings (safety limits, approval mode). Their actions are renderer functions declared `allowedCallers: "rendererOnly"` and `requiresUserActivation: true`. They call the HTTP API directly with the user's session and are never sent to the agent. The agent may place such a card only by referring to an ID (an approval request, a printer, a settings section). The renderer fetches every value the card shows (printer, material, temperatures, duration) from the API by that ID, never from the agent's payload, so an agent cannot dress up a card. A secure input's value goes to the API and never into the data model the agent can read. The agent learns only the outcome (for example, "approved").
- **Not:** a WebView, which feels non-native and puts a browser engine between the user and the safety buttons. Not our own format, because A2UI already gives catalog-bounded, schema-validated, code-free UI. Not Flutter, which would reverse ADR-0014 for one feature.

### Consequences
- Good: The model can only compose components we ship; safety buttons and secrets are structurally out of its reach.
- Good: The same catalog can later render in a web dashboard with the official React renderer.
- Bad: We maintain a React Native renderer. It is bounded by the conformance suite and pinned to spec v1.0.
- Bad: A2UI is young and its spec moves (v0.8 is already deprecated). Pin the version and upgrade deliberately.
