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

When the Assistant cannot answer (no model API key, the model is down; `app-socket.md`, "Degraded states"), the conversation shows the notice, and with no key an `Enter your API key` button opens Settings. Everything in the frame keeps working.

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
5. **This printer:** the printer's effective profile, the same data the Assistant reads (`get_printer_profile`, ADR-0033), from `GET /v1/printers/{printer_id}/profile` on the page's refresh: bed size, nozzle (size and material), bed levelling, extruder, hottest allowed (nozzle and bed: the caps in force, the profile's `temperature_caps`, or `Not set` while one is unknown), firmware, connection; a value no source knows is left out. Each value has a small source mark: `From printer` (green), `Usual for this model` (amber) or `Set by you` (accent), and from M1-27 `Told the Assistant` (an agent's value; an outside agent by its name) or `Checked by you` once the person confirmed it (`configuration.md`, "Source marks, history and Undo"). Two values on one row (the nozzle's size and material, the two caps) share a mark when they share a source, and take a row each when they do not. A cap in force is `Set by you` unless it is the printer's own reported maximum (`From printer`): a catalog value never sets a cap. `Change` opens the printer profile form ("The profile form"), saved as one settings change by the person. From M1-27:
   - Under the value an agent set, its change's `Undo` (outlined), one tap: `POST /v1/settings/printer/{printer_id}/versions/{version}/undo`, a person's tap. A refusal because the value changed since says so in one line.
   - Where the printer is in `auto_approve` and the nozzle or loaded material is an agent's value no person has checked, one line `Is this right?` with `Yes`: `POST /v1/settings/printer/{printer_id}/confirm` with the key and the layer's version. Until then auto-approve asks the person for this printer (`safety-policy.md`, "Setting classes").
   - A proposal waiting for this printer (`GET /v1/settings/proposals?printer_id=`) shows as one row, `Suggested change` with who suggested it, that opens the `SettingsCard` proposal view (`app-socket.md`, "Proposals").
6. **Logbook** (M1-27; `printer-logbook.md`): the latest five entries (`GET /v1/printers/{printer_id}/log`), each one line: its kind in plain words, its short text, when, and its source (`You`, `You, told the Assistant`, `Detected`, `The Assistant thinks`). An entry with changes lists them under it (`Nozzle 0.4 → 0.6 mm`) with `Undo` on each that is not undone. An open question shows `Did you relevel?` (or the entry's question) with `Yes` and `No`, a person's tap (`POST …/log/{entry_id}/answer`). A reminder due shows first (`Relevel due · 52 prints`). At the bottom, `Log a change` opens a sheet: one-tap kinds (`Levelled`, `Nozzle changed`, `Hotend or part replaced`, `Filament loaded`, `Filament unloaded`, `Bed surface changed`, `Cleaned`, `Calibrated`, `Firmware updated`, `Moved`, `Problem`, `Maintenance`, `Note`), an optional line, `Earlier…` for another time, and `Save` (`POST /v1/printers/{printer_id}/log`, a person's tap). `See all` opens the whole logbook with kind and source filters; a long press on an entry offers `Edit` and `Delete` (asks first when it lists changes not undone; deleting never undoes them).
7. **Approvals:** `Before each print` with the printer's approval mode in plain words (`Always ask me`); a tap opens its settings (approval mode and safety limits, and the access code for a network printer).
8. **Recent prints:** the last few finished jobs for this printer (`Done`, `Failed`, `Cancelled`) with when.
9. `Ask about this printer`: puts `<name>: ` in the composer and returns to the chat; sends nothing.

The page refreshes with the frame. Everything on it reads the same API as the chips (`GET /v1/printers`, the printer's profile and settings, its jobs), so it works with the socket closed and without the model.

**Add printer** (the M1-19 flow, made smooth): two steps.
1. `Find your printer`: the scan starts on its own when the screen opens (`POST /v1/printers/scan`, a person's action), with one line `Plug it in by USB and switch it on.` and `Looking…` while it runs. Each found printer is a row: its name where known, else its connection (`USB · COM3`), and `New` or `Added` (already on this install, not tappable). A tap on a new one adds it with a default name (`POST /v1/printers`): the model of the catalog profile its scan entry matches, else the model it reports, else `Ender 3`. `Not listed?` opens short help (USB cable and driver; from M2, enter a network address). From M2 the scan also finds network printers on the local network, and a printer that needs an access code asks for it in a `SecureInput` before it is added.
2. `Is this right?`: the printer's details as read from it (M1-22) with their sources, and its name, editable. The app reads the new printer's profile (`GET /v1/printers/{printer_id}/profile`) and, while `Reading the printer…`, reads it again every couple of seconds until a value comes from the printer (at most about 15 s; a printer that reports nothing is shown with what the catalog knows). The rows are the profile form's values as prefilled ("The profile form"), each with its source mark. `Looks right` saves them as one settings change by the person, the form's change, with a changed name as `identity.name` in the same change; `Change something` opens the profile form in place (the same `SettingsCard` section as everywhere), saved by its own `Save`, and `Done` leaves (a changed name is then its own change). A refused change shows the server's words and stays. Either way the printer page opens next.

## The menu
A list that replaces the chat until Back. Each entry is a row with a mark, a title and one muted line of counts (`2 connected`, `1 printing · 2 waiting`, `5 saved`); a number badge shows on Jobs while something needs this person. At the bottom, apart from the list: **`Stop everything`** (the kill switch, red, full width) with one muted line under it, `Stops all printers and pauses agents`.
- **Printers:** see "Printers and the printer page".
- **Jobs:** every job from `GET /v1/jobs`, newest first, grouped as `Waiting for approval` (`awaiting_approval`), `Active` (`delivering`, `awaiting_bed_clear`, `starting`, `printing`, `paused`), `Up next` (`draft`, `slicing`, `ready`, `queued`) and `Finished` (`completed`, `failed`, `cancelled`, `not_delivered`). A row shows the job's name, printer, state in plain words and time. A waiting job shows its approval card; an active or queued job shows `Cancel` (human-only `CancelJobButton`). There is no button that creates a job.
- **Projects** (P1-14; `projects.md`): every project from `GET /v1/projects`, most recently updated first, with its thumbnail, and `Archived` below. A tap opens the project: its photos, renders and files; its designs and their versions, each opening the 3D preview (with the human-only `Approve for printing` on a design's latest built version while it is in review); its notes (add, edit, delete); its print jobs; and the person's own `Rename`, `Archive`, `Export` (Android's share sheet) and `Delete` (with a confirmation naming what goes). `Ask about this project` fills the composer with the project's name and sends nothing. No button there starts a design, slices or prints.
- **Settings:** the model API key; each printer's profile ("The profile form"), approval mode, safety limits and (network printers) access code; from P1 the scan tier: the detected tier, the GPU and the pin (`photos-to-cad.md`, "A pinned lower tier"). At the bottom, one `Open-source licences` link opens the third-party notices (as today).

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
| See a printer's profile and where each value came from (M1-23) | `get_printer_profile` |
| Change a printer's profile (M1-23) | `request_settings_change` places `SettingsCard` (`machine_profile`) |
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
| See projects: files, photos, renders, versions, notes, print jobs (P1) | `list_projects`, `get_project` (places `ProjectCard`) |
| Add a note to a project (P1) | `add_project_note` (the Assistant writes it, as the author) |
| Edit or delete a note; rename, archive, export or delete a project (P1) | `request_project_change` places `ProjectCard` |
| See a design version in 3D (P1) | `render_preview` places `DesignPreview` |
| Approve a design version for printing (P1) | `ApproveDesignButton`, pinned to `DesignPreview` |
| Pin a lower scan tier, detect again (P1) | `get_compute_status` places `ComputeTierCard` |
| See a printer's logbook, its questions and reminders (M1-27) | `get_printer_log` |
| Log a change (M1-27) | `log_printer_event` (the entry is marked `You, told the Assistant`), with `update_printer_setup` for the set-up it changed |
| Answer a `Did you…?` question (M1-27) | `log_printer_event` (`answer`) |
| Undo a change the Assistant made (M1-27) | `update_printer_setup` (the earlier values, read with `get_printer_log`) |
| Confirm a value the Assistant set (M1-27) | `request_settings_change` places `SettingsCard` (`proposal`) with the value as it is; saving it makes it the person's |
| Save or dismiss a suggested change (M1-27) | `request_settings_change` places `SettingsCard` (`proposal`) |

Not from the chat: the API key while the Assistant has none, releasing the kill switch (the Assistant is suspended while it is engaged, `app-socket.md` "Degraded states"; the tray can release it too), editing or deleting a logbook entry a person or detection wrote (an agent corrects only its own entries with `log_printer_event`, and never deletes one; ADR-0037), and the licence notices. A change that adds an action to the frame adds its row here and its way from the chat in the same change. A test lists the frame's actions and fails if one has no row, or if an untagged row has no action; a row tagged with the package that builds it (`(P1)`, `(M1-27)`) is planned, and the package removes the tag.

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
- The profile form (`machine_profile`): `profile_form_prefills_detected_then_catalog`; `profile_form_marks_each_source`; `profile_form_saves_as_one_person_change`; `profile_form_in_printer_settings_matches_add_flow` (Add printer's `Looks right` sends what the form's `Save` sends for the same printer); a card without a printer ID is not placed.
- Logbook (M1-27): `log_a_change_writes_one_entry_as_the_person`; `did_you_yes_no_answers_the_detected_entry`; `undo_reverts_the_assistant_change`; the source marks show for every entry and every profile value; nothing in the logbook sends anything to the Assistant.
- Proposals (M1-27): `proposal_card_shows_now_and_proposed_and_saves_only_on_tap` (the values come from the API by ID; `Save` sends one change by the person with `proposal_id`; `Not now` dismisses; no code path saves without the button's own press).
- Design: the frame and the cards take colours, type and sizes only from the one theme module (no colour literal elsewhere); light and dark both render; every pressable is at least 44 × 44; no rendered text in the frame shows a raw state name, an ID or a code (a test renders each screen in every state and scans the text).
