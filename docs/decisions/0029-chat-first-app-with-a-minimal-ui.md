# Chat-first app with a minimal UI around the chat

## Status
Accepted (2026-12-02). Owner's product decision. Amends ADR-0021 (the app part) as described below; the shared tool layer and the human-only rules of ADR-0021 and ADR-0022 are unchanged. Amended by ADR-0035: the minimal UI is the phone's; the Windows app shows everything, and may create a job and ask for approval for a person at the PC.

## Context and Problem Statement
ADR-0021 made the Android app agent-first: no manual workflows, one chat with cards, a status strip and a few plain screens. As built (M1-11, M1-18, M1-19), the plain parts grew piece by piece and now sit stacked above the chat: the status strip, a Stop button per printer, the kill switch, the manual controls and three tab buttons. The chat gets what room is left.

The owner wants a **minimal UI around the Assistant chat**, while keeping the chat **the main way to do anything and everything**. What does the UI hold, and how do we keep the chat able to do everything the UI does?

## Decision Drivers
- The chat is the product: it gets the screen, and every task can be done there.
- D1 safety: Stop, the kill switch and approvals work at once, without the model and without typing. Nothing a person taps passes through an agent (ADR-0021, ADR-0022, CLAUDE.md rule 6).
- The model can be down or have no key: the person can still see printers, approve, stop, pause and change settings.
- Small: few screens, built from what exists.

## Considered Options
1. **Chat as the home screen inside a thin frame:** a header with printer chips, a menu button and Stop; an approvals banner above the composer; a printer sheet and four menu screens (Printers, Jobs, Settings, Notices). The UI shows and controls what exists; work starts in the chat. Every UI action is also reachable from the chat.
2. Keep today's layout and tidy it: the stack above the chat stays and keeps eating the screen.
3. A conventional app (printers, files, jobs, a print button) with the chat as one tab: makes the chat optional, against the owner's direction.

## Decision Outcome
Chosen: option 1. The layout is specified in `docs/specs/app-ui.md`.

- **The chat is the home screen** and takes the screen below a one-line header. Nothing else is stacked above it.
- **The frame:** the header holds the menu button, one chip per printer (state, temperatures or progress; a tap opens that printer's sheet) and Stop. An approvals banner above the composer shows prints waiting for the person; a tap shows the approval card. Quick prompts above an empty composer only put text in the composer; the person sends it.
- **The UI does not start work.** Uploading, slicing, queueing and printing start in the chat. The UI shows printers and jobs and offers the controls a person needs on what already exists: approve or deny, cancel, Stop, the kill switch, pause and resume, heat and home, settings, adding a printer, the model API key.
- **Parity rule:** everything a person can do in the UI can also be done from the chat, either by a tool the Assistant calls or by a human-only card the Assistant places in the chat, which only the person's tap completes. A change that adds a UI action without a way to it from the chat is incomplete. The exceptions are the things the chat cannot do for itself: entering the model API key while the Assistant has none, and reading the licence notices.
- **Closing today's gap:** the chat cannot find or add a printer. The `scan_for_printers` and `add_printer` tools (`mcp-tools.md`, scope `prepare`) move from M2 into M1. An agent adds only USB printers, with no access code, and the printer starts with no machine profile: its caps are unknown, so the policy and the bridge refuse heating and starts until the person picks a profile or sets the limits in a settings card placed in the chat (a new `machine_profile` section). An agent never sets a cap, so CLAUDE.md rule 6 holds.
- **Safety controls stay one tap away.** With one active printer, Stop in the header stops it at once; with several, it opens a sheet with Stop for each and the kill switch. The approvals banner, Stop and every human-only card work without the model.

## Consequences
- Good: the chat gets the screen; the app reads as one conversation with a thin frame.
- Good: the parity rule keeps the chat able to do everything, and a test can check it against the UI's actions.
- Good: when the model is down or has no key, the frame still covers seeing, approving, stopping and settings.
- Bad: two ways to do the same thing (a menu screen and the chat) must be kept in step. The parity rule and its test are the guard.
- Bad: agents can now add a printer. Mitigated: USB only, no access code, no profile until a person sets one, `always_ask`, and the kill switch suspends it like every `prepare` tool.

## More Information
- `docs/specs/app-ui.md` (new), `mcp-tools.md` and `printers-api.md` (the two tools), `app-socket.md` (cards).
- Work packages M1-20 (chat tools for printers) and M1-21 (the app's frame).
