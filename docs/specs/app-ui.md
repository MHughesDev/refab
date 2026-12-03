# Android app: the chat and the frame around it (draft v0)

The paired phone's screens (ADR-0029). The phone is the minimal one; the Windows app shows everything (ADR-0035, `desktop-app.md`). The chat is the home screen and the main way to do anything; a thin frame around it shows the printers and holds the controls a person needs on what already exists. The pairing screen, the card catalog (`apps/mobile/src/a2ui`), the app socket (`app-socket.md`) and the API (`jobs-api.md`, `printers-api.md`) are unchanged by this spec except where it says so.

## Home: the chat
From top to bottom, on one screen:

1. **Header**, one line, always visible (on every screen of a paired phone, not only the chat):
   - **Menu** (left, the `☰` glyph): opens the menu.
   - **Printer chips:** one per printer, oldest first, scrolling sideways if they do not fit. A chip shows a status mark, the printer's name and at most one short word: printing shows a progress ring and `42%`; otherwise a dot and `Ready` (idle), `Heating`, `Paused`, `Busy`, `Offline` (also when the PC's bridge is offline or the printer has not reported yet), `Error`, or `Needs you` (a job waiting for this person's approval or bed-clear, or a fault pause). Temperatures are on the printer page, not the chip. A tap opens the printer page. With no printers, one chip reads `Add a printer` and opens Add printer.
   - **Stop** (right, red, a square mark and the word `Stop`), shown when there is at least one printer: see "Stop and the kill switch".
2. **Connection notice**, only when the PC cannot be reached or its certificate changed (as today).
3. **Conversation:** the Assistant chat with its cards, and the in-app events while the app is open, as today. It fills the rest of the screen. An empty conversation shows, at the bottom near the composer, a heading `What shall we make?`, one muted line `Print a file, fix a broken part, or ask about your printers.`, and three **suggestions**, each a button with a mark and a few words. A tap puts its text in the composer and never sends it. They follow what exists: with no printer, `Add my printer` first; with a job printing, `How is my print going?` first; otherwise `Print a file`, `Make a part from photos` (once Photos → CAD is served; until then `Check my printer`), `Design something new`.
4. **Approval card**, pinned above the composer only while a print waits for this person's approval: the human-only `ApprovalCard` itself, placed by the app by approval request ID, so one look and one tap decide. It shows `Needs your OK`, the job and printer (`Wall bracket on MK4`), one line of facts (time, material, temperatures; from M1-27 a nozzle or loaded material an agent set carries `Told the Assistant`, and a printer name an agent set carries `Named by the Assistant` and the connection, `configuration.md`), who asked for it (`Asked by Refab Assistant`), the bed-clear tick `The bed is clear` where required, and `Not now` (deny) and `Approve`. With several waiting it shows the oldest and `+N more`, which opens Jobs at `Waiting for approval`. The card comes from `GET /v1/jobs?active_only=true` (jobs `awaiting_approval` with an `approval_request_id`) on the same refresh as the chips, so it works without the model.
5. **Composer**, as today.

When the Assistant cannot answer (`app-socket.md`, "Degraded states"), the conversation shows the status's `message` in one line (the app's own words for the reason when the PC sends none), and one button that fixes it where one can: `Enter your API key` (`no_api_key`) or `Assistant settings` (`tools_unsupported`, or `model_unreachable` for the address: its two messages that name the address), each opening Settings → Assistant. Everything in the frame keeps working.

**When the Assistant is off** (`turned_off`, the provider `none`; ADR-0038): the conversation shows the earlier messages, if any, and at the bottom, in place of the composer and the suggestions:
- `The Assistant is off`;
- one muted line: `Use Claude or another agent on your PC: open the Windows app, then Phones & agents.`;
- `Assistant settings` (outlined), which opens Settings → Assistant.

Nothing can be typed to the Assistant while it is off, so the composer is not shown. The header, the approval card, Stop, the kill switch, the printers, Jobs and Settings work as always: none of them needs a model.

The frame refreshes from the API every few seconds and after each of its own taps: `GET /v1/printers`, `GET /v1/devices`, each printer's settings, `GET /v1/jobs?active_only=true` and `GET /v1/kill-switch`. None of it needs the app socket or the model. A read that fails leaves the part it feeds as it was (no jobs: no approval card and no Pause or Resume; no kill-switch state: Stop shows).

## Stop and the kill switch
- A printer is **active** while it is printing, paused, preparing, or has a heater target above 0.
- With exactly one active printer, one tap on Stop sends Stop Printer for it (`POST /v1/printers/{printer_id}/stop`, a person's tap, as today).
- Otherwise a tap opens the **Stop sheet**: `Stop <name>` for every printer and `Stop everything`, each one tap. After a stop, a short confirmation names what stopped (`Ender 3 stopped`).
- The sheet opens at once, from what the app already holds: no request, no model.
- Stop and the kill switch also stay on each printer's page (Stop) and at the bottom of the menu (`Stop everything`).
- While the kill switch is engaged (`GET /v1/kill-switch`), the header shows `Kill switch on` in place of Stop (a tap opens the menu), and the menu shows `Release kill switch` in place of the kill switch: `POST /v1/kill-switch/release`, a human-only action like engaging it (a one-shot user activation from the button's own press, straight to the API with the phone's credential, never placed by or reachable from the Assistant). Each printer's page keeps its Stop.

## Printers and the printer page
The owner: "go to the printers view and see which ones are connected and their status; click any printer to view its details page, with everything a person needs and everything the agent needs" (ADR-0035).

**Printers** (menu → Printers): every printer, oldest first, one row each: a printer mark, the name, and one line with its status mark and word, plus at most one fact (`Printing · 42% · 38 min left`, `Ready`, `Needs your OK`, `Offline · 2 h ago`). A tap opens the printer page. At the bottom, the primary `Add printer` opens Add printer. With no printers: `No printers yet` · `Add printer`.

**The printer page** replaces the printer sheet. A full screen, opened from a chip, from Printers, or from a card; Back returns. Header: Back, the printer's name, and red `Stop` (Stop Printer for this printer, one tap, as today), shown in every state so the person's Stop never depends on what the app believes the printer is doing. Then top to bottom, each part shown only when it applies:
1. **Status:** the status word, the current job's name, its progress bar, `42%` and `Layer 63 of 150 · 38 min left`; when the printer is offline, when the PC last heard from it and one line on what to check.
2. **Temperatures:** two big tiles, `Nozzle` and `Bed`, each the current reading with its target under it (`of 215°`).
3. **Controls:** the manual controls of M1-18 for this printer under the same rules: `Pause` or `Resume` while a job is printing or paused, `Home` and `Heat` (set a heater) while ready.
4. **Up next:** the running job (`delivering`, `awaiting_bed_clear`, `starting`, `printing`, `paused`) when it is not already the status, then its queued jobs (`draft`, `slicing`, `ready`, `queued`) in queue order, from `GET /v1/jobs?printer_id=&active_only=true`. A row shows the name and its time, and an × that is the human-only `CancelJobButton`. Nothing here creates or starts a job.
5. **This printer:** the printer's effective profile, the same data the Assistant reads (`get_printer_profile`, ADR-0033), from `GET /v1/printers/{printer_id}/profile` on the page's refresh: bed size, nozzle (size and material), bed levelling, extruder, hottest allowed (nozzle and bed: the caps in force, the profile's `temperature_caps`, or `Not set` while one is unknown), firmware, connection; a value no source knows is left out. Each value has a small source mark: `From printer` (green), `Usual for this model` (amber) or `Set by you` (accent), and `Told the Assistant` (an agent's value; an outside agent by its name) or `Checked by you` once the person confirmed it (`configuration.md`, "Source marks, history and Undo"). Two values on one row (the nozzle's size and material, the two caps) share a mark when they share a source, and take a row each when they do not. A cap in force is `Set by you` unless it is the printer's own reported maximum (`From printer`): a catalog value never sets a cap. `Change` opens the printer profile form ("The profile form"), saved as one settings change by the person. And:
   - Under the value an agent set, its change's `Undo` (outlined), one tap: `POST /v1/settings/printer/{printer_id}/versions/{version}/undo`, a person's tap. A refusal because the value changed since says so in one line (`That value changed since, so it was not undone.`). After an Undo the value is the person's (`Set by you`) and the page reads it again.
   - Where the printer is in `auto_approve` and the nozzle or loaded material is an agent's value no person has checked, one line `Is this right?` with `Yes`: `POST /v1/settings/printer/{printer_id}/confirm` with the key and the layer's version. Until then auto-approve asks the person for this printer (`safety-policy.md`, "Setting classes").
   - Each proposal waiting for this printer (`GET /v1/settings/proposals?printer_id=`) shows as one row, `Suggested change` with who suggested it (`Suggested by the Assistant`), that opens the `SettingsCard` proposal view (`app-socket.md`, "Proposals") on its own screen, placed by the app by proposal ID. The view reads the proposal by its ID and shows each key in plain words, `Now` and `Proposed` side by side, a `Safety` mark on a safety key, and the reason as the agent's words (`The Assistant: “…”`). The person may change a proposed value before saving; turning on auto-approve shows the standing acknowledgment, unticked, and `Save` waits for it. `Not now` dismisses (`POST /v1/settings/proposals/{proposal_id}/dismiss`); `Save` sends one change by the person with the proposal's `base_version` and `proposal_id`, only from the button's own press. A version conflict shows the values now and the next `Save` uses that version. A closed proposal shows only its outcome: `Saved`, `Not now`, `Replaced by a newer one` or `Expired`.
6. **Logbook** (`printer-logbook.md`): the latest five entries (`GET /v1/printers/{printer_id}/log`), each one line: its kind in plain words, its short text, when, and its source (`You`, `You, told the Assistant`, `Detected`, `The Assistant thinks`). An entry with changes lists them under it (`Nozzle 0.4 → 0.6 mm`) with `Undo` on each that is not undone. An open question shows `Did you relevel?` (or the entry's question) with `Yes` and `No`, a person's tap (`POST …/log/{entry_id}/answer`). A reminder due shows first (`Relevel due · 52 prints`). At the bottom, `Log a change` opens a sheet: one-tap kinds (`Levelled`, `Nozzle changed`, `Hotend or part replaced`, `Filament loaded`, `Filament unloaded`, `Bed surface changed`, `Cleaned`, `Calibrated`, `Firmware updated`, `Moved`, `Problem`, `Maintenance`, `Note`), an optional line (`Not for passwords or codes.`), `Earlier…` for another time (`An hour ago`, `Yesterday`, `2 days ago`, `A week ago`), and `Save` (`POST /v1/printers/{printer_id}/log`, a person's tap; it waits for a kind). `See all` (shown once there is an entry) opens the whole logbook on its own screen, newest first, with source filters (`Everyone`, then each source) and kind filters (`Everything`, then each kind), and `Show more` while there are more. A long press on an entry (or the screen reader's action) opens `Edit entry`: its kind and line, `Save` (`PATCH …/log/{entry_id}`) and `Delete` (`DELETE …/log/{entry_id}`), which asks first when the entry lists changes not undone; deleting never undoes them.
7. **Approvals:** `Before each print` with the printer's approval mode in plain words (`Always ask me`); a tap opens its settings (approval mode and safety limits, and the access code for a network printer).
8. **Recent prints:** the last few finished jobs for this printer (`Done`, `Failed`, `Cancelled`) with when.
9. `Ask about this printer`: puts `<name>: ` in the composer and returns to the chat; sends nothing.

The page refreshes with the frame. Everything on it reads the same API as the chips (`GET /v1/printers`, the printer's profile and settings, its jobs), so it works with the socket closed and without the model.

**Add printer** (the M1-19 flow, made smooth): two steps.
1. `Find your printer`: the scan starts on its own when the screen opens (`POST /v1/printers/scan`, a person's action), with one line `Plug it in by USB and switch it on.` and `Looking…` while it runs. Each found printer is a row: its name where known, else its connection (`USB · COM3`), and `New` or `Added` (already on this install, not tappable). A tap on a new one adds it with a default name (`POST /v1/printers`): the model of the catalog profile its scan entry matches, else the model it reports, else `3D printer`: never a model's name the printer did not give, so no catalog profile (and none of its temperature limits) is suggested from a guess. `Not listed?` opens short help (USB cable and driver; from M2, enter a network address). From M2 the scan also finds network printers on the local network, and a printer that needs an access code asks for it in a `SecureInput` before it is added.
2. `Is this right?`: the printer's details as read from it (M1-22) with their sources, and its name, editable. The app reads the new printer's profile (`GET /v1/printers/{printer_id}/profile`) and, while `Reading the printer…`, reads it again every couple of seconds until a value comes from the printer (at most about 15 s; a printer that reports nothing is shown with what the catalog knows). The rows are the profile form's values as prefilled ("The profile form"), each with its source mark. `Looks right` saves them as one settings change by the person, the form's change, with a changed name as `identity.name` in the same change; `Change something` opens the profile form in place (the same `SettingsCard` section as everywhere), saved by its own `Save`, and `Done` leaves (a changed name is then its own change). A refused change shows the server's words and stays. Either way the printer page opens next.

## The menu
A list that replaces the chat until Back. Each entry is a row with a mark, a title and one muted line of counts (`2 connected`, `1 printing · 2 waiting`, `5 saved`); a number badge shows on Jobs while something needs this person. At the bottom, apart from the list: **`Stop everything`** (the kill switch, red, full width) with one muted line under it, `Stops all printers and pauses agents`.
- **Printers:** see "Printers and the printer page".
- **Jobs:** every job from `GET /v1/jobs`, newest first, grouped as `Waiting for approval` (`awaiting_approval`), `Active` (`delivering`, `awaiting_bed_clear`, `starting`, `printing`, `paused`), `Up next` (`draft`, `slicing`, `ready`, `queued`) and `Finished` (`completed`, `failed`, `cancelled`, `not_delivered`). A row shows the job's name, printer, state in plain words and time. A waiting job shows its approval card; an active or queued job shows `Cancel` (human-only `CancelJobButton`). There is no button that creates a job.
- **Projects** (P1-14; `projects.md`): every project from `GET /v1/projects?status=all`, most recently updated first, the active ones and then `Archived`. A row shows a folder mark, the name and one muted line (`2 designs · 14 files · 3 notes · 2 h ago`); a tap opens the project (`GET /v1/projects/{project_id}`): top to bottom, its designs and their versions, each version with its state in plain words and its change summary (with the human-only `Approve for printing` on a design's latest built version while it is in review, and a version opening the 3D preview, once `ApproveDesignButton` and `DesignPreview` are built, P1-11); its files grouped by role (`Photos`, `Renders`, `Models`, `CAD`, `G-code`, `Scans`, `Other files`), each file named in plain words (`Photo 1`, `Control knob v1 · STL`, an uploaded file by its name) with its size, the first six of a group and `and N more`; its notes, newest first, each with its author and when, and `Add note` (an active project only: a line under the input says notes are not for passwords or codes; `POST /v1/projects/{project_id}/notes`, a person's tap); its print jobs, each with its printer, state in plain words and when. `Ask about this project` fills the composer with the project's name (`Amplifier knob: `), returns to the chat and sends nothing. No button there starts a design, slices, uploads or prints. The person's own controls (P1-17) are `ProjectCard`'s, their way from the chat (`app-socket.md`, "Cards"; parity rule), placed by the app on the page by the project's ID: `Edit` and `Delete` on each note (in place of the plain list of notes), and at the foot of the page, after `Ask about this project`, `Rename`, `Archive` (`Unarchive` for an archived project), `Export` (the `.refab` file downloaded over the pinned connection, then Android's share sheet) and `Delete` (with a confirmation naming what goes). After a rename the title follows; after a delete the page says the project is gone and Back returns to the list. Photos and renders show a small picture beside their name, read over the pinned connection (at most 8 MB each; a picture that cannot be read leaves the name alone).
- **Settings:** `Assistant` (see "Settings → Assistant"); each printer's profile ("The profile form"), approval mode, safety limits and (network printers) access code; from P1 the scan tier: the detected tier, the GPU and the pin (`photos-to-cad.md`, "A pinned lower tier"), as the `ComputeTierCard` the app places there (P1-17), with the pin's choices and `Detect again`. At the bottom, one `Open-source licences` link opens the third-party notices (as today).

## Settings → Assistant (ADR-0038)
Which model the Assistant uses, its key, its limits. A full screen from Settings; everything on it is a person's own action (`app-socket.md`, "Settings", "Check connection", "The model API keys"). From top to bottom:
1. **`Model provider`**, three choices, each with one muted line:
   - `Anthropic` · `Claude, with your Anthropic API key.`
   - `OpenAI-compatible` · `A cloud provider, or a model on this PC or your network.`
   - `Off` · `No built-in Assistant. Use an agent on your PC instead.`
2. **`Address`** (OpenAI-compatible only): a text field, with the hint `http://127.0.0.1:11434/v1`. Under it one muted line: `http only for this PC or your local network; https for anything else.` A refused address (`422 invalid_value` with `detail.reason`) says why in one line, in the words of the address rule: `Use https for this address.` (`http_needs_local_address`), `Remove the name and password from the address.` (`credentials_in_url`), `Remove the part after ? or #.` (`query_or_fragment`), `That's Refab's own address.` (`own_address`), `Use an address that starts with https:// or http://.` (`not_a_url`, `scheme_not_allowed`), or `Refab can't send anything to that address.` (`address_not_allowed`).
3. **`Model`**: a text field; for Anthropic it starts as `claude-sonnet-5-5`. For OpenAI-compatible, `Choose…` lists the models the address offers (`GET /v1/assistant/models`), as suggestions the person picks from; with none listed, the person types the ID.
4. **`API key`**, a secure field, never shown, never in the chat:
   - Anthropic: the `model-api-key`. Shows `Set` or `Not set`, with `Enter key` or `Replace` and `Remove`.
   - OpenAI-compatible: the `openai-compatible-api-key`, marked `Optional`, with one muted line `Most models on your own PC need no key.` Shows `Set for <origin>` (`Set for https://openrouter.ai`; the scheme's default port is left out), `Not set`, or, when the address changed to another origin, `Enter it again for the new address` with `Enter key` and `Remove`. The address on the screen counts as soon as it is typed: an origin other than the key's asks for the key again before anything is saved. The key is saved for the origin of the saved address (`PUT … {value, origin}`), so the address is saved first: while the address on the screen is not the saved one, `Enter key` waits, with one muted line `Save the address first.` A `409 origin_changed` or `no_base_url` reloads the screen and says `The address changed. Check it, then enter the key again.`
   - `Enter key` (or `Replace`) opens the secure field (masked, no autofill, no suggestions) with `Save key`. The typed value lives only in that field until `Save key` sends it, once, to `PUT /v1/secrets/…`; the field then empties and closes, and the screen shows only whether a key is set. A key is never read back, so it is never shown again. `Remove` sends `DELETE /v1/secrets/…`.
   - Off: not shown.
5. **`Check connection`** (outlined; not shown when Off): runs Check connection on the saved settings and shows the outcome in place, as a mark and its `message` (`app-socket.md`): `Works` (green), `Can't use tools`, `Key refused` or `Can't reach it` (amber), each with its one line. The last check of the saved settings (`GET /v1/assistant`'s `check`) shows the same way when the screen opens. A check that does not run says why: `A check is already running.` (`check_running`), `Wait a minute, then check again.` (`rate_limited`), `This month's limit is reached.` (`usage_cap_reached`).
6. **`Monthly limit`**: the cap in tokens, with this month's use under it (`1.2 M of 5 M tokens this month`; under a million `350 k`, under a thousand the number), and `about` before the number when the month is estimated (`about 1.2 M`), with one muted line `This address doesn't report usage, so Refab estimates it.`
7. **`Keep chat for`**: the retention, in days.

At the bottom, the primary **`Save`** sends the changes on the screen as one change by the person (`PATCH /v1/assistant/settings` with `base_version` and only the keys that changed), only from its own press; choosing a provider or typing in a field sends nothing. `Save` is offered once something changed. A save that changed the provider, address or model runs Check connection at once (not after a switch to Off) and shows its outcome. Switching to OpenAI-compatible needs an address and a model before `Save` is offered; switching to Off asks nothing and keeps the address and model for later. A `409 version_conflict` reloads the screen with the values now.

One muted line under the provider choice while OpenAI-compatible is chosen: `Smaller models may use tools less reliably.`

The Assistant may suggest a change here: it shows as the `SettingsCard` proposal, the same now-and-proposed view as a printer's (`app-socket.md`, "Settings"), and `Save` there is this screen's `Save`. A key is never suggested and never asked for in the chat.

As built (M1-31): the screen is the frame's own, opened by `Assistant` at the top of Settings, and by `Enter your API key` and `Assistant settings` in the chat; the API reader, the types and the form's rules (what changed, what `Save` sends, the key's state for an origin, the words for each outcome) are in `packages/client` (`assistant/settings.ts`), so the Windows app's Settings → Assistant uses the same. The card catalog is not changed by M1-31: the `SettingsCard` section `assistant`, and `checkAssistantConnection` in the `SettingsCard` after a `proposal` save, are still to be built there, with the function added to the catalog's human-only functions and the server's `HUMAN_ONLY_FUNCTIONS` together.

## Design
The owner's direction: minimal, intuitive, little to read. The reference screens are in `docs/design/app-screens/` (Home first open, Home printing with an approval, the printer page, Printers, the menu, Add printer find and confirm, Projects, a project; the Windows app's screens are `Desktop*` and follow `desktop-app.md`). Where this text and the screens differ, this text wins.

**Principles**
- **Glance, then tap.** Status is a mark and one word; numbers are big; a person never reads a sentence to know what is happening.
- **Few words.** A label is at most three words, a verb where it acts (`Approve`, `Stop`, `Looks right`). At most one muted line explains a screen; longer text appears only when something is wrong, and then with one button that fixes it.
- **Plain words, not system words.** `Ready` not `Idle`, `Needs your OK` not `awaiting_approval`, `Not now` not `Deny`, `Up next` not `Queued`, `From printer` not `detected`. Never show an ID, a state name or a code.
- **One primary action per screen**, in the accent colour, at the bottom within thumb reach. Secondary actions are outlined. Red is only for Stop and Stop everything.
- **Things appear only when they apply** (Pause while printing, Home while idle, the approval card while one waits). Nothing is shown disabled without a reason next to it.
- **Every tap answers at once:** a pressed state, then a short confirmation in place (`Sent`, `Ender 3 stopped`) or the change itself.
- **Empty states** are one line and one button (`No printers yet` · `Add printer`).

**Look**
- Type: the platform's system font. Sizes 13 (meta), 15 (secondary), 16 (body), 20 (screen title), 26 (home heading), 30 (big numbers); weights 400 and 600.
- Colour tokens, light / dark: background `#FAFAF8` / `#111214`; surface `#FFFFFF` / `#1A1C1F`; text `#16181B` / `#F2F2F0`; muted text `#5E636B` / `#A3A8B0`; hairline `#E6E6E1` / `#2C2F34`; accent `#2457D6` / `#6F95F2`; stop `#C62828` / `#E05252`; status ready `#2E7D4F`, needs you `#B26A00`, offline `#8A8F98`. The app follows the phone's light or dark setting. Text meets 4.5:1 on its background: text on the accent and stop colours is white in light mode and the dark background colour in dark mode (white on `#6F95F2` or `#E05252` falls short). The status colours are for marks (dots, rings), not for text.
- Shape: pill buttons and chips; 16 px corners on tiles and cards, 24 px on the top of sheets; hairline dividers; no shadows except under a sheet; no gradients.
- Marks: one small set of line icons drawn in the app (menu, back, close, stop square, pause, play, plus, send, printer, list, folder, settings, file, camera, chat, share), 1.8–2 px strokes, always with a text label or an accessibility label.
- Touch targets at least 44 × 44 px, the header's chips and Stop included (the reference screens draw them 36 and 40 px tall); primary buttons 52–56 px tall.
- Sheets slide up from the bottom and close by swipe, Back or ×; full screens (menu, Printers, the printer page, Projects) slide in from the side and close by Back.

The cards the Assistant places (`apps/mobile/src/a2ui`) use the same tokens, type and shapes.

## What the UI never does
It never uploads, slices, queues or starts a print, and never offers a workflow for them: those start in the chat. It never shows a human-only control without the person's own tap behind it, and never sends anything to the Assistant on its own: suggestions and `Ask about this printer` only fill the composer.

## Parity with the chat
Everything a person can do in the frame can be done from the chat, by a tool the Assistant calls (`mcp-tools.md`) or by a human-only card the Assistant places (`app-socket.md`, "Cards"), which only the person's tap completes:

| In the frame | From the chat |
|---|---|
| See printers, their status and jobs | `list_printers`, `get_printer_status`, `list_jobs`, `get_job` |
| See a printer's profile and where each value came from | `get_printer_profile` |
| Change a printer's profile | `request_settings_change` places `SettingsCard` (`machine_profile`) |
| See a printer's running and queued jobs | `list_jobs` (with `printer_id`), `get_job` |
| Approve or deny a print | `ApprovalCard` (placed after `request_print`) |
| Cancel a job | `cancel_job`, or `CancelJobButton` |
| Stop a printer | `StopPrinterButton` |
| Kill switch | `KillSwitch` |
| Pause, resume, heat, home | `pause_job`, `resume_job`, `set_temperature`, `home` |
| Find and add a USB printer | `scan_for_printers`, `add_printer`, then `SettingsCard` (`machine_profile`) |
| Approval mode, safety limits | `get_settings`; `request_settings_change` places `SettingsCard` |
| A network printer's access code | `SecureInput` (`access_code`) |
| The model API key | `SecureInput` (as M1-14 built it; M1-31 removes this row with the old control: from then on no key is entered from the chat, see "Settings → Assistant (ADR-0038)" below) |
| See projects: files, photos, renders, versions, notes, print jobs | `list_projects`, `get_project` |
| Add a note to a project | `add_project_note` (the Assistant writes it, as the author) |
| Edit or delete a note; rename, archive, export or delete a project | `request_project_change` places `ProjectCard` |
| See a design version in 3D (P1) | `render_preview` places `DesignPreview` |
| Approve a design version for printing (P1) | `ApproveDesignButton`, pinned to `DesignPreview` |
| Pin a lower scan tier, detect again | `get_compute_status` places `ComputeTierCard` |
| See a printer's logbook, its questions and reminders | `get_printer_log` |
| Log a change | `log_printer_event` (the entry is marked `You, told the Assistant`), with `update_printer_setup` for the set-up it changed |
| Answer a `Did you…?` question | `log_printer_event` (`answer`) |
| Undo a change the Assistant made | `update_printer_setup` (the earlier values, read with `get_printer_log`) |
| Confirm a value the Assistant set | `request_settings_change` places `SettingsCard` (`proposal`) with the value as it is; saving it makes it the person's |
| Save or dismiss a suggested change | `request_settings_change` places `SettingsCard` (`proposal`) |

Not from the chat: the OpenAI-compatible key, and from M1-31 the Anthropic key too (a secure field in Settings → Assistant only; ADR-0038), releasing the kill switch (the Assistant is suspended while it is engaged, `app-socket.md` "Degraded states"; the tray can release it too), editing or deleting a logbook entry a person or detection wrote (an agent corrects only its own entries with `log_printer_event`, and never deletes one; ADR-0037), and the licence notices. A change that adds an action to the frame adds its row here and its way from the chat in the same change. A test lists the frame's actions and fails if one has no row, or if an untagged row has no action; a row tagged with the package that builds it (`(P1)`, `(M1-27)`) is planned, and the package removes the tag.

### Settings → Assistant (ADR-0038)
M1-31 builds these on the phone and removes each row's tag. The Assistant can only prepare these changes, for the person's own tap: a `SettingsCard` with the proposed values (`section: "proposal"`), or the Assistant section as a card (`section: "assistant"`). It never chooses the provider, the address or the model itself: those decide where the person's data goes. A key is entered only in the secure field of Settings → Assistant.

| In the frame | From the chat |
|---|---|
| Choose the model provider (Anthropic, OpenAI-compatible, Off) (M1-31) | `request_settings_change` (`assistant.provider`) places `SettingsCard` (`proposal`) |
| Set the address (OpenAI-compatible) (M1-31) | `request_settings_change` (`assistant.base_url`) places `SettingsCard` (`proposal`) |
| Set the model, or pick one the address lists (M1-31) | `request_settings_change` (`assistant.model`) places `SettingsCard` (`proposal`) |
| Set the monthly limit and how long the chat is kept (M1-31) | `request_settings_change` (`assistant.monthly_cap_tokens`, `assistant.retention_days`) places `SettingsCard` (`proposal`) |
| Check connection (M1-31) | `SettingsCard` (`assistant`) or (`proposal`): `Check connection` in the card, the person's press |
| See this month's usage and whether it is estimated (M1-31) | `SettingsCard` (`assistant`) |

Not from the chat: entering, replacing or removing either key (the Anthropic key and the OpenAI-compatible key), which only the secure field of Settings → Assistant takes; and, while the Assistant is off or cannot answer, every row above, since there is no chat to ask: Settings → Assistant is the way back.

## The profile form
The printer profile form (ADR-0033) is the `SettingsCard` section `machine_profile` (catalog: `section` and `saveSettings` take `machine_profile`). The Assistant places it by printer ID; the app places the same card in Add printer (`Change something`), on the printer page (`Change`) and in each printer's settings, so it is one form everywhere. Like every human-only card it shows only what it reads from the API by that ID (the profile and the printer's name) and saves only from the person's own tap (rule 6): an agent never fills or saves it.

**Fields**, each with its source mark (`From printer`, `Usual for this model`, `Set by you`), and `Not known` where no source has a value:
- `Model`: the app's catalog profiles (`printers-api.md`, "Printer profile"; the one table in `refab-catalog.ts`) and `None of these`.
- `Bed size`: x, y and z in mm.
- `Nozzle`: its diameter in mm, and its material.
- `Bed levelling`: `None`, `By hand`, `Probe` or `Mesh` (`none`, `manual`, `abl`, `mesh`).
- `Extruder`: `Direct drive` or `Bowden`.
- `Hottest nozzle` and `Hottest bed`, in °C: the printer's maxima (`machine.max_nozzle_c`, `machine.max_bed_c`), which with the safety limits make the caps.

**Prefilled** from the profile: each field takes the profile's value and source (the person's, then the printer's, then the picked catalog profile's). A field no source knows takes the chosen catalog profile's value, marked `Usual for this model`. The chosen catalog profile is the one the person picked before (`catalog_profile`), else the one the printer matches (its name or its firmware names the model, compared without case, spaces and dashes), else none. Choosing another model refills the fields that came from the catalog; a field the person typed in, or that is the person's or the printer's, stays. A field the person changes is marked `Set by you`.

**Saving** (`Save`; `Looks right` in Add printer) is one `PATCH /v1/settings/printer/{printer_id}` by the person, with no `base_version` (detection may write the printer's layer meanwhile):
- `machine.catalog_profile`: the chosen catalog profile's `id`, `name` and values, with its `identity.make` and `identity.model`; `None of these` unsets a catalog profile picked before;
- each field the person changed, and each field filled from the catalog, as its `machine.*` key, so the person has confirmed it: a catalog value becomes a cap only this way;
- a field the person cleared that was theirs is unset; a value from the printer is not copied, so it keeps following what the printer reports.

With nothing to change, nothing is sent. A refused change shows the server's words; nothing is saved. `saveSettings`'s patch is `{section: "machine_profile", set, unset}`, built by the card from the form, never from an agent's message.

## Tests
- The header, the approval card and Stop render from the API alone, with the socket closed.
- Stop: one active printer stops in one tap; several open the sheet; the sheet needs no request to open.
- The kill switch engaged shows in the header and the menu; its release is a person's tap.
- An empty chat shows the heading, one line and three suggestions that follow what exists; a suggestion and `Ask about this printer` fill the composer and send nothing.
- The Jobs screen has no create action; Cancel and Approve are the human-only components.
- The printer page lists its running job and its queued jobs in order, each with the human-only Cancel; its parts appear only in the states that allow them; `This printer` shows every profile value with its source.
- Printers lists every printer with one status word; Add printer starts the scan on open and offers only printers not yet added.
- The parity table covers every action the frame offers.
- Settings → Assistant (ADR-0038; M1-31): `provider_change_saves_only_on_a_persons_tap` (choosing a provider or typing sends nothing; one `PATCH` with `base_version`, only from `Save`'s press); `key_field_is_a_secure_input_and_never_shown_again` (a masked field whose value goes only to `PUT /v1/secrets/…`, once, never into a socket frame, the screen or another request; it empties after `Save key`; no key field in any card, the composer or a `SettingsCard`); `changing_the_address_asks_for_the_key_again` (another origin on the screen or saved shows `Enter it again for the new address`; `Enter key` waits for the saved address; the OpenAI-compatible key is sent with the saved address's origin); `check_connection_result_in_plain_words` (each outcome's mark and message, from a recorded answer, and a refused address in the rule's words); `assistant_off_notice_points_to_the_windows_app` (the notice, the muted line and `Assistant settings` in place of the composer; the frame, Stop and the approval card still render).
- The profile form (`machine_profile`): `profile_form_prefills_detected_then_catalog`; `profile_form_marks_each_source`; `profile_form_saves_as_one_person_change`; `profile_form_in_printer_settings_matches_add_flow` (Add printer's `Looks right` sends what the form's `Save` sends for the same printer); a card without a printer ID is not placed.
- Logbook: `log_a_change_writes_one_entry_as_the_person`; `did_you_yes_no_answers_the_detected_entry`; `undo_reverts_the_assistant_change`; the source marks show for every entry and every profile value; nothing in the logbook sends anything to the Assistant.
- Proposals: `proposal_card_shows_now_and_proposed_and_saves_only_on_tap` (the values come from the API by ID; `Save` sends one change by the person with `proposal_id`; `Not now` dismisses; no code path saves without the button's own press).
- Projects (P1-14): `projects_screen_lists_newest_first` (active first, then `Archived`, each most recently updated first); `project_page_shows_files_by_role` (each role's group, every file named in plain words, no ID); `ask_about_this_project_fills_the_composer` (and sends nothing); `project_screens_have_no_create_or_print_action` (outside `ProjectCard`'s own controls, the only request the screens send is a person's note); adding a note is one request by the person, and an archived project has no `Add note`.
- Project controls (P1-17): `project_controls_need_the_persons_tap` (every control of `ProjectCard` and `ProjectImportCard` runs only from its own button's press, through the human-only gate; an agent message naming one of their functions is refused, and nothing goes to the Assistant); `delete_asks_naming_what_goes` (the question names the project and its designs, files and notes, and only `Delete for good` sends `DELETE`); `export_downloads_over_the_pinned_connection_only` (the archive comes through the pinned module, with the paired fingerprint and https only, into a local file the share sheet gets; nothing on the socket); `parity_rows_for_project_controls_have_a_chat_path` (the project page's controls are `ProjectCard`'s and the scan tier's are `ComputeTierCard`'s, each with its row).
- Design: the frame and the cards take colours, type and sizes only from the one theme module (no colour literal elsewhere); light and dark both render; every pressable is at least 44 × 44; no rendered text in the frame shows a raw state name, an ID or a code (a test renders each screen in every state and scans the text).
