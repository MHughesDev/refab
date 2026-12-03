# Android app: the chat and the frame around it (draft v0)

The paired phone's screens (ADR-0029). The chat is the home screen and the main way to do anything; a thin frame around it shows the printers and holds the controls a person needs on what already exists. The pairing screen, the card catalog (`apps/mobile/src/a2ui`), the app socket (`app-socket.md`) and the API (`jobs-api.md`, `printers-api.md`) are unchanged by this spec except where it says so.

## Home: the chat
From top to bottom, on one screen:

1. **Header**, one line, always visible (on every screen of a paired phone, not only the chat):
   - **Menu** (left, the `☰` glyph): opens the menu.
   - **Printer chips:** one per printer, oldest first, scrolling sideways if they do not fit. A chip shows the printer's name and one short status: `Printing 42%`, `Paused`, `Heating`, `Idle 24°/22°` (nozzle/bed, rounded, when the PC reports them; else `Idle`), `Busy`, `Offline` (also when the PC's bridge is offline or the printer has not reported yet), `Error`. A tap opens the printer sheet. With no printers, one chip reads `Add a printer` and opens Add printer.
   - **Stop** (right, red), shown when there is at least one printer: see "Stop and the kill switch".
2. **Connection notice**, only when the PC cannot be reached or its certificate changed (as today).
3. **Conversation:** the Assistant chat with its cards, and the in-app events while the app is open, as today. It fills the rest of the screen. An empty conversation shows one hint line, plain muted text: `Ask me to print a file, check a printer or add one.`
4. **Approvals banner**, only while a print waits for this person's approval: `Waiting for your approval: <job> on <printer>`, `+N more` when several. A tap shows the approval card(s), placed by the app by approval request ID (the human-only `ApprovalCard`), in a sheet over the chat. The banner comes from `GET /v1/jobs?active_only=true` (jobs `awaiting_approval` with an `approval_request_id`) on the same refresh as the chips, so it works without the model.
5. **Composer**, as today.

When the Assistant cannot answer (no model API key, the model is down; `app-socket.md`, "Degraded states"), the conversation shows the notice, and with no key an `Enter your API key` button opens Settings. Everything in the frame keeps working.

The frame refreshes from the API every few seconds and after each of its own taps: `GET /v1/printers`, `GET /v1/devices`, each printer's settings, `GET /v1/jobs?active_only=true` and `GET /v1/kill-switch`. None of it needs the app socket or the model. A read that fails leaves the part it feeds as it was (no jobs: no banner and no Pause or Resume; no kill-switch state: Stop shows).

## Stop and the kill switch
- A printer is **active** while it is printing, paused, preparing, or has a heater target above 0.
- With exactly one active printer, Stop reads `Stop <name>` and one tap sends Stop Printer for it (`POST /v1/printers/{printer_id}/stop`, a person's tap, as today).
- Otherwise a tap opens the **Stop sheet**: `Stop <name>` for every printer and `Stop everything (kill switch)`, each one tap.
- The sheet opens at once, from what the app already holds: no request, no model.
- Stop and the kill switch also stay in each printer's sheet (Stop) and at the top of the menu (kill switch).
- While the kill switch is engaged (`GET /v1/kill-switch`), the header shows `Kill switch on` in place of Stop (a tap opens the menu), and the menu shows `Release kill switch` in place of the kill switch: `POST /v1/kill-switch/release`, a human-only action like engaging it (a one-shot user activation from the button's own press, straight to the API with the phone's credential, never placed by or reachable from the Assistant). Each printer's sheet keeps its Stop.

## The printer sheet
Opened from a chip or from Printers. For one printer:
- its status, temperatures, current job and progress, when the PC last heard from it and both auto-approve switches (what the status strip showed);
- its jobs, under the status: the running job (`delivering`, `awaiting_bed_clear`, `starting`, `printing`, `paused`) with its progress, then its queued jobs (`draft`, `slicing`, `ready`, `queued`) in queue order, from the Jobs screen's reader filtered to this printer (`GET /v1/jobs?printer_id=&active_only=true`), read when the sheet opens and on each refresh. A row shows the job's name, state and time, and `Cancel` (human-only `CancelJobButton`). Nothing here creates or starts a job;
- the manual controls of M1-18 for this printer: Pause or Resume, set a heater, Home all, under the same rules (shown only in the states `jobs-api.md` allows);
- `Stop <name>`;
- `Settings` (its approval mode and safety limits, and its access code for a network printer);
- `Ask about this printer`: closes the sheet and puts `<name>: ` in the composer.

## The menu
A list that replaces the chat until Back:
- **Kill switch** (see above).
- **Printers:** each printer with its chip status; a tap opens its sheet. `Add printer` opens the M1-19 flow.
- **Jobs:** every job from `GET /v1/jobs`, newest first, grouped as `Waiting for approval` (`awaiting_approval`), `Active` (`delivering`, `awaiting_bed_clear`, `starting`, `printing`, `paused`), `Queued` (`draft`, `slicing`, `ready`, `queued`) and `Finished` (`completed`, `failed`, `cancelled`, `not_delivered`). A row shows the job's name, printer, state and time. A waiting job shows its approval card; an active or queued job shows `Cancel` (human-only `CancelJobButton`). There is no button that creates a job.
- **Settings:** the model API key; each printer's approval mode, safety limits and (network printers) access code. At the bottom, one `Open-source licences` link opens the third-party notices (as today).

## Look
Minimal and plain:
- The platform's system font, in two sizes: body and heading.
- One accent color, used only for the single primary action on a screen (Send in the chat). Red only for Stop and the kill switch. Everything else is neutral grey: text, secondary buttons, chips, notices.
- No icons except the menu glyph, no images, no shadows, no gradients, no card borders: hairline dividers only, and generous spacing.
- Short labels. Explanatory text only when something is wrong or missing.
- A control appears only in the state where it applies.
- Built from the app's own `kit.ts` primitives, no UI library. A sheet is a full-screen view under the header, with Back.

The cards the Assistant places (`apps/mobile/src/a2ui`) keep their own look.

## What the UI never does
It never uploads, slices, queues or starts a print, and never offers a workflow for them: those start in the chat. It never shows a human-only control without the person's own tap behind it, and never sends anything to the Assistant on its own: `Ask about this printer` only fills the composer.

## Parity with the chat
Everything a person can do in the frame can be done from the chat, by a tool the Assistant calls (`mcp-tools.md`) or by a human-only card the Assistant places (`app-socket.md`, "Cards"), which only the person's tap completes:

| In the frame | From the chat |
|---|---|
| See printers, their status and jobs | `list_printers`, `get_printer_status`, `list_jobs`, `get_job` |
| See a printer's running and queued jobs | `list_jobs` (with `printer_id`), `get_job` |
| Approve or deny a print | `ApprovalCard` (placed after `request_print`) |
| Cancel a job | `cancel_job`, or `CancelJobButton` |
| Stop a printer | `StopPrinterButton` |
| Kill switch | `KillSwitch` |
| Pause, resume, heat, home | `pause_job`, `resume_job`, `set_temperature`, `home` |
| Find and add a USB printer | `scan_for_printers`, `add_printer`, then `SettingsCard` (`machine_profile`) |
| Approval mode, safety limits | `get_settings`; `request_settings_change` places `SettingsCard` |
| A network printer's access code | `SecureInput` (`access_code`) |
| The model API key | `SecureInput` (once the Assistant can answer) |

Not from the chat: the API key while the Assistant has none, releasing the kill switch (the Assistant is suspended while it is engaged, `app-socket.md` "Degraded states"; the tray can release it too), and the licence notices. A change that adds an action to the frame adds its row here and its way from the chat in the same change. A test lists the frame's actions and fails if one has no row.

## The `machine_profile` settings section
A new `SettingsCard` section (catalog: `section` gains `machine_profile`; so does `saveSettings`, whose patch is `{section: "machine_profile", profileId}`). It shows the app's machine profiles (`printers-api.md`, "Machine profiles"; the one table in `refab-catalog.ts`, shared with Add printer) and a `None of these` choice that opens the safety limits section in the same card. Saving applies the chosen profile as one settings change by the person (`PATCH /v1/settings/printer/{printer_id}` with the profile's settings in `set`), exactly as the Add printer flow does. It is placed by printer ID like every human-only card.

## Tests
- The header, banner and Stop render from the API alone, with the socket closed.
- Stop: one active printer stops in one tap; several open the sheet; the sheet needs no request to open.
- The kill switch engaged shows in the header and the menu; its release is a person's tap.
- An empty chat shows one hint line; `Ask about this printer` fills the composer and sends nothing.
- The Jobs screen has no create action; Cancel and Approve are the human-only components.
- The printer sheet lists its running job and its queued jobs in order, each with the human-only Cancel.
- The parity table covers every action the frame offers.
- `machine_profile`: the card saves the profile as the person; a card without a printer ID is not placed.
