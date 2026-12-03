# Android app: the chat and the frame around it (draft v0)

The paired phone's screens (ADR-0029). The chat is the home screen and the main way to do anything; a thin frame around it shows the printers and holds the controls a person needs on what already exists. The pairing screen, the card catalog (`apps/mobile/src/a2ui`), the app socket (`app-socket.md`) and the API (`jobs-api.md`, `printers-api.md`) are unchanged by this spec except where it says so.

## Home: the chat
From top to bottom, on one screen:

1. **Header**, one line, always visible:
   - **Menu** (left): opens the menu.
   - **Printer chips:** one per printer, oldest first, scrolling sideways if they do not fit. A chip shows the printer's name and one short status: `Printing 42%`, `Paused`, `Idle 24°/22°` (nozzle/bed), `Offline`, `Error`. Its color follows the status strip's tone. A tap opens the printer sheet. With no printers, one chip reads `Add a printer` and opens Add printer.
   - **Stop** (right, red), shown when there is at least one printer: see "Stop and the kill switch".
2. **Connection notice**, only when the PC cannot be reached or its certificate changed (as today).
3. **Conversation:** the Assistant chat with its cards, as today. It fills the rest of the screen.
4. **Approvals banner**, only while a print waits for this person's approval: `Waiting for your approval: <job> on <printer>`, `+N more` when several. A tap shows the approval card(s), placed by the app by approval request ID (the human-only `ApprovalCard`), in a sheet over the chat. The banner comes from `GET /v1/jobs` (`awaiting_approval`) on the same refresh as the chips, so it works without the model.
5. **Quick prompts**, only above an empty composer in a conversation with no messages yet: a row of short prompts, for example `Print a file`, `What's printing?`, `Add a printer`, `Heat the bed to 60 °C`. A tap puts the text in the composer and never sends it.
6. **Composer**, as today.

When the Assistant cannot answer (no model API key, the model is down; `app-socket.md`, "Degraded states"), the conversation shows the notice, and with no key a `Enter your API key` button opens Settings. Everything in the frame keeps working.

## Stop and the kill switch
- With exactly one printer that is printing, paused or heating, Stop reads `Stop <name>` and one tap sends Stop Printer for it (`POST /v1/printers/{printer_id}/stop`, a person's tap, as today).
- Otherwise a tap opens the **Stop sheet**: `Stop <name>` for every printer and `Stop everything (kill switch)`, each one tap.
- The sheet opens at once, from what the app already holds: no request, no model.
- Stop and the kill switch also stay in each printer's sheet (Stop) and at the top of the menu (kill switch). While the kill switch is engaged, the header shows `Kill switch on` in place of Stop, and the menu shows its release (human-only, as today).

## The printer sheet
Opened from a chip or from Printers. For one printer:
- its status, temperatures, current job and progress (as the status strip shows today);
- the manual controls of M1-18 for this printer: Pause or Resume, set a heater, Home all, under the same rules (shown only in the states `jobs-api.md` allows);
- `Stop <name>`;
- `Settings` (its approval mode and safety limits);
- `Ask about this printer`: closes the sheet and puts `<name>: ` in the composer.

## The menu
A list that replaces the chat until Back:
- **Kill switch** (see above).
- **Printers:** each printer with its chip status; a tap opens its sheet. `Add printer` opens the M1-19 flow.
- **Jobs:** every job from `GET /v1/jobs`, newest first, grouped as `Waiting for approval`, `Active`, `Queued` and `Finished`. A row shows the job's name, printer, state and time. A waiting job shows its approval card; an active or queued job shows `Cancel` (human-only `CancelJobButton`). There is no button that creates a job.
- **Projects** (P1-14; `projects.md`): every project from `GET /v1/projects`, most recently updated first, with its thumbnail, and `Archived` below. A tap opens the project: its photos, renders and files; its designs and their versions, each opening the 3D preview (with the human-only `Approve for printing` on a design's latest built version while it is in review); its notes (add, edit, delete); its print jobs; and the person's own `Rename`, `Archive`, `Export` (Android's share sheet) and `Delete` (with a confirmation naming what goes). `Ask about this project` fills the composer with the project's name and ID and sends nothing. No button there starts a design, slices or prints.
- **Settings:** as today (the model API key; each printer's approval mode and safety limits), and from P1 the scan tier: the detected tier, the GPU and the pin (`photos-to-cad.md`, "A pinned lower tier").
- **Notices:** as today.

## What the UI never does
It never uploads, slices, queues or starts a print, and never offers a workflow for them: those start in the chat. It never shows a human-only control without the person's own tap behind it, and never sends anything to the Assistant on its own: quick prompts and `Ask about this printer` only fill the composer.

## Parity with the chat
Everything a person can do in the frame can be done from the chat, by a tool the Assistant calls (`mcp-tools.md`) or by a human-only card the Assistant places (`app-socket.md`, "Cards"), which only the person's tap completes:

| In the frame | From the chat |
|---|---|
| See printers, their status and jobs | `list_printers`, `get_printer_status`, `list_jobs`, `get_job` |
| Approve or deny a print | `ApprovalCard` (placed after `request_print`) |
| Cancel a job | `cancel_job`, or `CancelJobButton` |
| Stop a printer | `StopPrinterButton` |
| Kill switch | `KillSwitch` |
| Pause, resume, heat, home | `pause_job`, `resume_job`, `set_temperature`, `home` |
| Find and add a USB printer | `scan_for_printers`, `add_printer`, then `SettingsCard` (`machine_profile`) |
| Approval mode, safety limits | `get_settings`; `request_settings_change` places `SettingsCard` |
| The model API key | `SecureInput` (once the Assistant can answer) |
| See projects: files, photos, renders, versions, notes, print jobs (P1) | `list_projects`, `get_project` (places `ProjectCard`) |
| Add a note to a project (P1) | `add_project_note` (the Assistant writes it, as the author) |
| Edit or delete a note; rename, archive, export or delete a project (P1) | `request_project_change` places `ProjectCard` |
| See a design version in 3D (P1) | `render_preview` places `DesignPreview` |
| Approve a design version for printing (P1) | `ApproveDesignButton`, pinned to `DesignPreview` |
| Pin a lower scan tier, detect again (P1) | `get_compute_status` places `ComputeTierCard` |

Not from the chat: the API key while the Assistant has none, and the licence notices. A change that adds an action to the frame adds its row here and its way from the chat in the same change. A test lists the frame's actions and fails if one has no row.

## The `machine_profile` settings section
A new `SettingsCard` section (catalog: `section` gains `machine_profile`; so does `saveSettings`). It shows the app's machine profiles (`printers-api.md`, "Machine profiles") and a `None of these` choice that opens the safety limits section. Saving applies the chosen profile as one settings change by the person (`PATCH /v1/settings/printer/{printer_id}`), exactly as the Add printer flow does today. It is placed by printer ID like every human-only card.

## Tests
- The header, banner and Stop render from the API alone, with the socket closed.
- Stop: one active printer stops in one tap; several open the sheet; the sheet needs no request to open.
- Quick prompts and `Ask about this printer` fill the composer and send nothing.
- The Jobs screen has no create action; Cancel and Approve are the human-only components.
- The parity table covers every action the frame offers.
- `machine_profile`: the card saves the profile as the person; a card without a printer ID is not placed.
