# Windows app: the full control centre (draft v0)

The window of the one Refab app installed on the control PC (ADR-0035). The phone is the minimal remote (`app-ui.md`). The PC shows everything. This spec says what the window holds, how it reaches the server, and what it never does. The tray behaviour of M1-06 (start with Windows, supervising the server, pairing the bridge) is unchanged except where this spec says so.

## Running in the background
- Refab starts at Windows sign-in (`start_with_windows`, on by default) into the tray, with no window. The first run after install opens the window.
- Closing the window hides it (`keep_running_when_closed`, on by default). The server, bridge and workers keep running.
- With the setting off, closing asks first: `Quit Refab?`, with one line saying printing stops being watched. It never asks while a printer is active: it hides instead and shows a Windows notification saying why.
- The tray icon shows the overall state (ready, busy, needs you, error). Its menu holds `Open Refab`, `Stop everything` and `Quit Refab`.
  - As built (W-03): the state is the icon's tooltip (`Refab: ready`, `Refab: printing`, `Refab: needs you` for a fault pause, a printer error or an unpaired bridge, `Refab: the server is not running`); the icon image is the same in every state until state icons are drawn.
  - `Stop everything` in the tray menu engages the kill switch at once (a click on the tray's own menu, which no agent reaches) and says what happened in a Windows notification.
- `Quit Refab` while a printer is active asks for confirmation, naming the printers. The print itself goes on, because the printer runs its file, but nothing watches it or can stop it from Refab until the app is back.
  - The question shows in the window (it is brought forward): `Quit Refab?`, the line naming the printers, `Keep running` and red `Quit anyway`. `Quit anyway` is a press like any command that acts (`quit_app`).
  - A printer is active as in `app-ui.md` ("Stop and the kill switch"): printing, paused, preparing or finishing, a job on it, or a heater with a target above 0.
- A second launch focuses the running window; only one instance runs.

## How the window reaches the server
- The window is a Tauri web view. It calls only the app's Tauri commands (ADR-0019).
- Each command calls the server's HTTP API on 127.0.0.1 with the tray credential (`supervision-channel.md`), which stays in Rust and never enters the web view.
- The server treats these calls as a person at the PC, so tray-only routes are open to the window.
- Commands for human-only actions are invoked only from a pressed control. The front end passes the event's `isTrusted` user activation, and the Rust side refuses a call that lacks it (`not_user_activated`, logged). The tests prove that no code path calls these commands without a press.
  - **The press** (as built, W-03): `{trusted, at_ms, nonce}`, taken from the click, key press or form submit on that control: the event's `isTrusted`, the time in Unix milliseconds and a fresh random nonce. The Rust side accepts it once: `trusted` must be true, it must be at most 2 s old (as on the phone), and a nonce is never accepted twice. The front end refuses to send a command that acts without one, and Rust refuses again.
  - Every command that acts needs a press, not only the human-only ones: the person's controls (pause, resume, heat, home), the access code, phones, grants, the model API key, pairing the bridge, the General settings and `Quit anyway`. Reads need none.
- **The commands** (as built, W-03, W-05, W-06 and P1-16; `apps/bridge/src-tauri/src/window/command_list.rs`): the reads `status`, `printers`, `phones`, `grants`, `logs`, `autostart_enabled`, `window_settings`, `pairing_qr`, `project_file`, `update_status` (W-05), `third_party_notices` (P1-23, Settings › About); `api`; `assistant_connect` (W-06, below); and, each with a press, `assistant_send` (W-06), `stop_printer`, `set_access_code`, `add_network_printer` (M2-04), `set_allow_auto_approve`, `enable_phone_access`, `remove_phone`, `rename_phone`, `create_grant`, `rotate_grant_token`, `revoke_grant`, `set_model_api_key`, `pair_bridge`, `set_autostart`, `set_keep_running`, `quit_app`, `export_project`, `import_project`, `show_in_folder` (the Projects page, below); `check_for_updates`, `set_update_check_daily`, `install_update`, `install_update_when_idle`, `cancel_update_wait` (Settings › Updates, W-05; `releases.md`, "Updates").
  - `api` is the window's one way to the server's routes: it takes `{method, path, body}` (no address, no header) and answers `{status, body}`. Rust allows only the routes listed in `src/window/routes.rs`, each a route of `printers-api.md`, `jobs-api.md` or this spec (a test checks each is in its spec), checks the press for every route that is not a `GET`, adds the tray credential and calls 127.0.0.1. Anything else is refused `not_allowed` and nothing is sent. An answer that holds the tray credential is never handed to the web view. Bodies are never logged.
  - Stop on a printer is the tray's own `stop_printer`: it reaches the bridge's gate directly, so it works with the server down (`safety-policy.md`). The window's `api` does not list `POST /v1/printers/{printer_id}/stop`.
  - Home's `Today` and the Activity page read the activity log with `GET /v1/activity?limit=` (a person only; `jobs-api.md`, "Activity"). No ID in it is shown: who and what are put in words.
- Live updates come from the server's events (`GET /v1/notifications?after=`), polled every 2 s while the window is visible and every 30 s while it is hidden. The window shows no data older than 10 s without marking it stale.
  - As built: each poll reads the events after the last one seen, and the printers, bridges, jobs not yet final and the kill switch; a new event also brings the page's own data up to date. Past 10 s without a fresh read the page shows one line, `Not updated for N s`.
- The web view loads only the bundled app:
  - CSP `default-src 'self'`, no `unsafe-eval`, `connect-src` only to the Tauri IPC;
  - as built: `default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self'; connect-src ipc: http://ipc.localhost; object-src 'none'; frame-src 'none'; base-uri 'none'; form-action 'none'` (`data:` images are the pairing QR code, drawn in Rust);
  - no remote fonts, scripts or images; links to the web open in the default browser;
  - the Tauri capability file lists exactly the commands the window may call: `allow-<command>` for each command above, and `core:event:allow-listen` / `allow-unlisten` for the app's events (notifications, the quit question). The build step gives Tauri the same list (`AppManifest`), so a command not listed cannot be invoked.
- No agent, MCP client or Assistant tool can invoke a window command. The Assistant in the window is the same server-side Assistant as on the phone; it acts only through the tool layer.
- The window and the phone share `packages/client` (ADR-0035): the typed API client, the status words and the design tokens. It imports nothing platform-specific (no React Native, no Tauri, no DOM beyond an injected `fetch`), and its client takes an injected transport that receives the method, the API path, the headers and the JSON body, and returns the status and body. The transport adds the server's address and the credential; the client never holds either. On the phone the transport is the pinned HTTPS client with the phone's credential. In the window it calls the app's Tauri commands under the rules above: the tray credential stays in Rust, and a human-only action still needs the press's user activation.

## Layout
- A window at least 960 × 640, opening at 1280 × 800 or the last size. As built (W-03): it opens at 1280 × 800, centred; remembering the last size needs a window-state plugin and comes later.
- **Sidebar** (232 px) with the `Refab` wordmark and the pages:

  | Page | Count shown |
  |---|---|
  | Home | none |
  | Printers | number of printers |
  | Jobs | `N waiting`, with a badge while something needs the person |
  | Projects | number saved |
  | Assistant | none |
  | Phones & agents | number of phones paired |
  | Activity | none |
  | Settings | none |

  At the bottom of the sidebar:
  - **the PC panel:** a status mark and word for the server, bridge and workers, and the version with its update state;
  - **`Stop everything`:** the kill switch, red, always visible. While it is engaged, it reads `Kill switch on` and offers `Release`.
- **Page:** a title (24 px) with the page's primary action on the right, and the page body. A printer, job or project opens as a page with a breadcrumb (`Printers › Ender 3`).
- Keyboard:
  - `Ctrl+1`…`Ctrl+8` go to the pages;
  - `Ctrl+K` searches printers, jobs and projects (as built in W-03: printers and the jobs not yet final; projects come with their page);
  - `Esc` closes a panel.
  - There is **no shortcut** for Stop, the kill switch, Approve or any physical action. Those are clicks.

## Pages
**Home.**
- `Needs your OK`: each approval waiting, as a band with the job, printer, time, material and temperatures, the `The bed is clear` tick where required, and `Not now` / `Approve` (human-only). Bed-clear requests and fault pauses waiting for a person show here too.
- Every printer as a card: name, status, the current job with progress and time left, temperatures, and `Stop` while active. A tap opens the printer.
- `Today`: the activity log's latest entries (time · who · what).
- `This PC`:
  - server uptime;
  - bridge connection;
  - workers and the scan tier with the GPU;
  - free disk on the data drive;
  - paired phones last seen;
  - the slicer found;
  - the update state;
  - the firewall (ADR-0048): whether Refab's Windows Firewall rules are in place, with `Fix` when any is missing (below, "As built (G-03)").

**Printers.**
- A table: name, status, current job and progress, nozzle and bed temperatures, connection, last heard from.
- The primary `Add printer` opens the same two steps as the phone (`app-ui.md`, "Add printer"), in a panel. At the PC, a network printer's access code is typed straight into the window's own secret field. The value goes from Rust to the server, never to logs and never back to the web view.

**A printer.** Two columns.
- **Left column:**
  - status: the job, progress, layer, started, time left and the expected end;
  - temperatures: big current and target numbers, and a line chart of the last 30 minutes, from readings the window received while it was running; nothing is stored for the chart;
  - controls by state, under the M1-18 rules: Pause or Resume; Home and Heat while ready;
  - `Up next`: a table with Cancel (human-only);
  - `Recent prints`: the last 20, each opening the job.
- **Right column:**
  - `This printer`: the effective profile (ADR-0033), every value with its source, and `Edit` for the same profile form as the phone. Model, firmware, bed size, nozzle, levelling, probe, maximum speeds, hottest allowed. This is exactly what the Assistant reads (`get_printer_profile`).
  - From ADR-0037: each value an agent set carries `Told the Assistant` (or the agent's name) with `Undo` on its change, `Checked by you` once confirmed, and, while the printer is in `auto_approve`, `Is this right?` with `Yes` on an unchecked nozzle or loaded material. A waiting proposal shows as `Suggested change`, opening the same proposal view as the phone (`app-socket.md`, "Proposals"): now and proposed side by side, the agent's reason, `Not now` and `Save`.
  - `Logbook` (`printer-logbook.md`): the printer's entries, newest first, as a table (when, kind, text, source, changes), with kind, source and date filters; reminders due at the top; `Did you…?` with `Yes` and `No`; `Undo` on each agent change not undone; `Edit` and `Delete` on any entry (deleting asks first when the entry lists changes not undone, and never undoes them); the primary `Log a change` opens the same kinds as the phone, an optional line and a date and time. Every write is the person's click, through `printers-api.md`'s logbook and settings routes.
  - `Safety`: the approval mode, the safety limits, and the tray-only **`Allow auto-approve`** tick for this printer. It is off by default, needs a click, and is greyed until M2 (ADR-0023). From M2-06 it is live (see "Per-printer settings (M2)").
  - `Connection`: the connection (port and baud, or address), the access code (`Replace` only, never shown), the last message time, and the last errors in plain words.
  - `Remove printer`: red text, refused while the printer is active, and it asks first.
- The header: the name, `Pause` or `Resume` when they apply, and red `Stop` while active.

**As built (W-03): Home, Printers and a printer.**
- Home's `Needs your OK` reads each waiting job's approval request (`GET /v1/approvals/{approval_request_id}`): job, printer, requested by, time, material, nozzle and bed. `Approve` sends the tick as `bed_clear_confirmed`; where bed-clear is required, `Approve` stays unavailable until the person ticks `The bed is clear` (the reason is shown next to it). A job waiting for the bed check at start shows `The bed is clear` + `Start`; a fault pause shows `Resume` (human-only, `POST /v1/jobs/{job_id}/resume`). Nothing here is ever done without the click.
- Home's `This PC` shows what the app knows today: the server, the bridge, phone access, the paired phone seen last, the update state with the version, and the firewall (G-03, below). Server uptime, workers, the scan tier, free disk and the slicer show once their reads exist (W-04, P1).

**As built (G-03, ADR-0048): the firewall in Home › This PC and on the pairing panel.**
- The tray's `status` carries `firewall`: `checked` (read at least once), `phones` (the server's inbound rule) and `workers` (the workers' rules), each `in_place`, `missing`, `wrong` or `unchecked` (a group is in place only when every rule of it is), `can_fix` (Windows), `fixing` (the administrator prompt is up), `message` (what the last `Fix` did, in words) and `rules` (each rule's name, group, state and problem, for Diagnostics). The tray reads it with `refab-api firewall status` (`worker-protocol.md`, "The firewall rules"; no administrator) when it starts, every 10 minutes and after `Fix`; off Windows nothing is run and every rule is `unchecked`.
- `This PC` has one line `Firewall`: `Checking…`; `Rules in place`; `Rule for phones missing: phones can't connect`; `Workers' rules missing: designs and scans are off`; both (`Rules missing: phones can't connect, and designs and scans are off`); `Waiting for Windows' administrator prompt…` while `Fix` runs; `Could not be checked`, or `Not checked on this system` off Windows. A rule that is there but wrong counts as missing.
- `Fix` shows when a rule is missing or wrong and `can_fix`: `fix_firewall`, with the press of its own button (tray only; no server route, no agent tool). Rust runs `<install>\refab-api.exe firewall add` through Windows' administrator prompt (`ShellExecuteExW`, `runas`), waits for it, reads the status again and answers the new `firewall` with its `message`: `Refab's firewall rules are in place.`; `The administrator prompt was declined, so nothing changed. …`; `Windows did not add every rule. …`; or that the prompt could not be shown. One at a time (`fix_running`).
- G-06: the server's compute status carries `firewall` too (`ok`, `missing`, `unknown`; `jobs-api.md`, `GET /v1/compute`), read in the server with the same reader. `This PC` reads it, and while the tray's own read has not answered for the phones' rule (`checked` false, or `phones` `unchecked`), the `Firewall` line says what the server read instead: `Rule for phones in place` or `Rule for phones missing: phones can't connect` (`unknown` leaves the tray's line). Read-only: `Fix` is still only the tray's. The chat's `ComputeTierCard` shows the same line as the phone's (`app-socket.md`, "Cards").
- The phone pairing panel (Phones & agents › Phones), whenever the server's rule is missing or wrong, shows a note above the rest: phones can't connect to this PC yet because Windows Firewall has no rule that lets them in on the private network; press `Fix` and allow the prompt, or run the installer again; and, if a phone still can't connect, make sure Windows calls the network Private, not Public. The note has its own `Fix`.
- The phone's pairing screen, when the PC does not answer, says the phone must be on the same network as the PC, and that Windows Firewall on the PC may be keeping phones out: Home › This PC, `Fix`, and the network set to Private.
- `Add printer` is a panel. Step 1, `Find your printer`, scans on open (`POST /v1/printers/scan`, a press: the click on `Add printer`) and lists what was found, `New` or `Added`, with `Scan again` and `Not listed?` (cable, power and USB driver help). The person picks a printer and types its name; `Add printer` adds it with that name (`POST /v1/printers`, its own press; it can be renamed later on the printer page). A network printer (from M2) asks for its API key in a password field before it is added, when the scan says it needs one; the key goes to Rust through its own command, `add_network_printer` (its own press), which puts it into the add request's body for the server and never hands it back: an answer that holds it is withheld. `api` refuses any body with an `access_code` and sends nothing. Step 2, `Is this right?`, shows the profile read from the printer with its sources. For a network printer, `Looks right` saves its reported hottest nozzle and bed as the person's (`printers-api.md`, "Confirming a network printer's profile"); without both it opens the profile form. For a USB printer without a catalog profile it offers the tick of the catalog profile the printer matches (`printers-api.md`, "Matching a printer to the catalog": its `machine_type`, firmware, model or name, the longest match), on, with what it sets, or `Creality Ender 3 (stock firmware)`, off, when it matches none (G-01); `Looks right` saves that catalog profile, when ticked, as one settings change (`PATCH /v1/settings/printer/{printer_id}`, its own press) and nothing else. `Change something` opens the profile form. Then the printer page opens.
- The printer page:
  - status: the job, progress, the layer (the bridge reports no layer count, so it is `Layer 63`, not `of 150`), time left and the expected end (`ends 14:32`); `Started` shows once the job view carries a start time;
  - the temperature chart is a small SVG drawn by the window: nozzle and bed, current and target, from the readings polled while the window ran, at most 30 minutes, kept in memory only;
  - controls: `Pause` while printing and `Resume` while paused (in the header), `Home all axes` while ready, and `Heat` / `Off` for the nozzle and the bed (a target in °C) while no job runs. The server and the bridge check every cap;
  - `Up next` and `Recent prints` read `GET /v1/jobs?printer_id=` (the last 20 finished);
  - `This printer` reads `GET /v1/printers/{printer_id}/profile` and shows every value with its source in words: `Set by you`, `From printer`, `Usual for this model`, or `Not known`. `Edit` opens the profile form: bed size, nozzle size, levelling, heated bed, hottest allowed (nozzle and bed); `Save` is one settings change by the person (`PATCH /v1/settings/printer/{printer_id}`, `machine.*`), refused with the server's own words when a value breaks a rule;
  - the ADR-0037 parts (agent marks, `Undo`, `Is this right?`, proposals, the logbook) are not built: their routes (M1-26) are not on the server yet. The parity table below lists them as unassigned;
  - `Safety` also has `Allowed macros` (G-09; `safety.allowed_macros`, `configuration.md`): the Klipper macros a person allows, each shown upper case, with `Remove` beside each, a field and `Add`. A name is 1–64 of `A-Z 0-9 _` (typed letters are upper-cased; anything else is refused in one line, `A macro name is 1–64 letters, digits or _.`), at most once. `Save macros` (a press, the window's `api` with `PATCH /v1/settings/printer/{printer_id}` and the settings' `base_version`) sends the whole list as one change by the person; nothing is sent while editing. One muted line: `Only you can change this list. An agent can never add a macro.` The phone shows it read-only (`app-ui.md`);
  - `Safety` shows the approval mode in words and the limits in force (`Hottest nozzle allowed`, `Hottest bed allowed`, from the profile's temperature caps); `Check the bed before each print` and changing any of them are in Settings › Printers & safety (W-04). The `Allow auto-approve` tick is the tray's own (`set_allow_auto_approve`): off by default, changed only by a click, greyed with `comes in M2` until then;
  - `Connection`: USB port and speed, or the network address; for a network printer its access code field (a password field, to the bridge's DPAPI store through `set_access_code`, never shown); when the PC last heard from it. The printer's last error shows in the status line in its own words;
  - `Rename` (G-01) in the header, beside the name: a field with the name and `Save` (its own press; `Cancel` or Escape leaves it), which sends `PATCH /v1/printers/{printer_id}` `{name}` and shows the new name in the header, Printers, Home and Jobs at the next read. An empty name or one over 64 characters is not sent (`Save` stays unavailable); a refusal shows the server's words and keeps the field open;
  - `Remove printer` asks first (`Remove Ender 3?`), is refused while the printer is active, and on `Remove` sends `DELETE /v1/printers/{printer_id}`, then returns to Printers.
- Jobs, Activity, Phones & agents' set-up text and Settings' groups are W-04's (see "As built (W-04)" below); the Assistant page is W-06's and Projects is P1-16's, below.

**Per-printer settings (M2).** M2-04 and M2-06 build these in the window, with the same rules and words as the phone (`app-ui.md`, "Network printers in Add printer (M2)" and "Per-printer settings (M2)"):
- `Add printer` finds network printers too, with `Enter its address` under `Not listed?` (`Check`: `POST /v1/printers/probe`, its own press; a found entry the PC has not checked shows `Type its address` and cannot be added) and the key typed in the window's own secret field (`add_network_printer`): the value goes from Rust into the add request's body, never to the web view or a log.
- `Safety` on the printer page: the approval mode and every auto-approve limit, the acknowledgment with `Renew` and `Turn off`, saved by a click as one settings change; and the **`Allow auto-approve`** tick (`set_allow_auto_approve`), live from M2-06: off by default, changed only by a click, with one line under it, `Lets this printer start prints on its own when auto-approve is on.` Unticking it makes every start ask; it does not end the acknowledgment. The window shows both switches together (`Auto-approve: on · This PC: off`) and why the system last turned it off.
- `Connection`: the address, `Use new address` when a scan found the printer elsewhere, `Is this still <name>?` with `It's the same printer` during an identity check, and `Replace API key` (`set_access_code`).
- Jobs show `Picked for you` on a routed job, and `Moved from <printer>` after a re-route.

**Jobs.**
- Filter pills: `All`, `Needs your OK`, `Printing`, `Up next`, `Finished`. Also search and a printer filter.
- A table: job, printer, status, progress or time, material, started.
- A detail panel for the selected job:
  - the file and its project;
  - the slicer settings used;
  - the timeline (created, approved and by whom, started, finished, and why it ended);
  - actions by state: Approve or Not now, Cancel, `Open in project`.
- The primary `Print a file`, for a person at the PC (ADR-0035):
  1. pick a G-code or model file (or drop one on the window) and a printer;
  2. Refab uploads it, creates the job (`POST /v1/jobs`) and asks for approval (`POST /v1/jobs/{id}/request-print`), exactly as the Assistant would;
  3. the approval then waits in `Needs your OK` like any other.
- `Print again` on a finished job does the same with the same file and printer.
- Neither action approves, ticks the bed-clear box or skips any policy check.

**Projects** (P1, `projects.md`).
- A grid of projects with thumbnails and the `Archived` filter.
- A project page:
  - a 3D view of its models (STL, 3MF, the latest design version);
  - photos;
  - design versions, with the human-only `Approve for printing` on the latest built version in review;
  - files, with `Show in folder`;
  - notes: add, edit, delete;
  - its prints.
- The person's own `Rename`, `Archive`, `Export…` (a save dialog for the `.refab` file), `Delete` (asks first, naming what goes) and, on the grid, `Import…`.

**As built (P1-16): Projects.**
- **The grid** reads `GET /v1/projects?status=` (`active`, or `archived` with the `Archived` filter) through `api`: each project's thumbnail (its latest `iso` render, else a plain tile), name, what it holds in words (`2 designs · 14 files · 3 notes`) and when it last changed. A card opens the project page. The primary `Import…`.
- **Files never travel through `api`**: its answers are JSON text. Three commands of the app carry them, and the web view never names a path on disk:
  - `project_file` (a read): a file's bytes, `GET /v1/files/{file_id}/content` in Rust, answered to the web view as raw bytes; at most 256 MiB (`too_large`). Photos and renders show as `data:` images (the CSP's `img-src`); models go to the 3D view.
  - `export_project` (a press): Rust opens Windows' save dialog with `<name>.refab`, then streams `GET /v1/projects/{project_id}/export` to a temporary file beside the chosen one (`<name>.refab.part`) and renames it once complete; a failed export leaves no file. Cancelling the dialog sends nothing.
  - `import_project` (a press): Rust opens Windows' open dialog for a `.refab` file and streams it as the body of `POST /v1/projects/import` (`application/zip`). Rust checks nothing inside the archive: the server checks it, and its refusal (`422 bad_project` with the first problem, `413 too_large`) shows in the server's own words. Cancelling sends nothing. On success the new project opens.
  - `show_in_folder` (a press): Rust reads the project's files (`GET /v1/projects/{project_id}/files`), takes the file's manifest path, checks it against the manifest's path rule (`projects.md`, "The project folder"), joins it under `<data folder>\files\projects\<project_id>\` and opens Explorer with the file selected. Nothing else is opened or run.
- **A project page** (`Projects › <name>`): in the header `Rename`, `Archive` (`Restore` for an archived project), `Export…` and red `Delete`.
  - **3D view:** three.js (MIT) in WebGL, drawing STL and 3MF, with the mouse to turn, pan and zoom. It opens on the latest design version's part (`from.kind: design_version`, the highest version of the newest design; its STL, else its 3MF), else the newest model; the person picks any other STL or 3MF of the project (models and scans) from a list. Without WebGL, one line says the 3D view cannot show on this PC; the rest of the page works.
  - **Photos:** thumbnails, in order.
  - **Designs:** each design, its state in words and its versions, newest first, each with its change summary, state in words and who approved it. `Approve for printing` shows only on a design's latest version, only while that version is built and the design is in review; it is a click with its own press (`POST /v1/design-versions/{version_id}/approve`, human-only, through `api`), and the line beside it says each print still asks for its own OK. A refusal (`version_not_built`, `version_not_latest`, `design_not_in_review`) shows in words.
  - **Files**, grouped by role (Models, Scans, CAD, G-code, Renders, Photos, Other files): name, size, when, and `Show in folder`.
  - **Notes**, newest first, with who wrote each: `Add note`, and `Edit` and `Delete` on every note (`POST`, `PATCH`, `DELETE` on the notes routes, each its own press). The editor says: `Notes are facts about the project. Never put a password or an access code here.`
  - **Prints:** the project's print jobs: name, printer, state in words, when.
- `Rename` (a field and `Save`) and `Archive`/`Restore` are `PATCH /v1/projects/{project_id}` (`{name}`, `{status}`), each its own press.
- `Delete` asks first, naming what goes: `Delete <name>?`, then `This deletes its N designs, N files (size) and N notes, and its folder on this PC. Its print history stays in Activity.` `Keep it` and red `Delete project` (`DELETE /v1/projects/{project_id}`, its own press); `409 project_in_use` shows in the server's words, and the page returns to the grid when the project is gone.
- The sidebar's count of saved projects is not built yet.

**As built (G-06): projects that need attention.**
- **The grid** shows a project that needs attention (`projects.md`, "Needs attention": its summary's `needs_attention`) with a plain `Needs attention` mark and the words of "What people see" with its problem. The card still opens the page.
- **The page** of such a project (`409 project_needs_attention`) shows its name in the header (from the refusal's `detail`), the same mark and words, and `Try again`, which reads the project again (opening it is the re-read); nothing else.
- The chat's `ProjectCard` shows the same mark and words in place of the project when its read is refused that way.

**Assistant.**
- The same conversation as the phone (one Assistant, one history), with a wider layout.
- The Refab cards render as web components of the same catalog (`app-socket.md`, "Cards"). Human-only cards complete only with a click in this window.
- When the Assistant cannot answer (`app-socket.md`, "Degraded states"), the page shows the status's message and one button that fixes it, as on the phone: without the provider's key, the key's secret field (the window's own, as for an access code: the value goes from Rust to the server, never to the web view or a log); otherwise `Assistant settings`.
- **When the Assistant is off** (`turned_off`; ADR-0038): `The Assistant is off`, one muted line `Use Claude Code, Claude Desktop or another agent on this PC.`, the primary `Set up an agent`, which opens Phones & agents at the agents' set-up, and `Assistant settings` (outlined). The earlier conversation stays readable; there is no composer. Everything else in the window works without a model.

**As built (W-06): the Assistant page.**
- **The socket stays in Rust.** The window never opens a socket. `assistant_connect` (a read) starts, once, the app's one connection to `GET /v1/app/socket` on 127.0.0.1 with the tray credential (`app-socket.md`, "Endpoint"), and answers whether it is open. Rust hands each server frame to the window as the app event `refab://assistant` (allowed by `core:event:allow-listen`), and the frame `{"type": "window.link", "open": true|false}` when the connection opens or closes. It passes on only the frame types of `app-socket.md` ("Server → app"), at most 1 MiB each, and never one that holds the tray credential. After a close it connects again by itself (every 2 s while the server runs; a restarted server's new credential is used).
- **`assistant_send`** (a press, like every command that acts) takes one app → server frame and sends it only while the socket is open: nothing is queued while it is closed, so nothing is replayed after a reconnect (`not_connected`). Rust takes only `user.text` (`message_id` 1–64 of `A-Z a-z 0-9 _ -`, `text` 1–8000 characters, no other field) and `a2ui` holding a renderer-to-agent `action` (`name`, `surfaceId`, `sourceComponentId`, `timestamp`, a `context` of at most 16 strings, numbers, booleans or `null`; nothing else) from an agent card, at most 64 KiB. Any other type, a `callAgentFunction`, `rendererFunctionResponse` or `error`, `metadata`, or a frame naming a human-only function or component anywhere (the catalog's list, read from `refab-catalog.ts` built into the app so a card or function the catalog gains is refused with no change in Rust, plus a fixed floor of the names `app-socket.md` gives) is refused here (`not_allowed`), before the server's own check. The press comes from the composer's `Send` (a click, or Enter in the field) or the agent card's own button.
- **The conversation.** On open the page reads `GET /v1/assistant/conversation?limit=50` (the person's and the Assistant's text) and `GET /v1/assistant` (the status), both through `api`, then appends what the socket brings. A `user.text` frame shows the person's message once (by `message_id`), whichever window or phone sent it. Cards are not part of the stored history: a card shows for as long as this window has been open.
- **Cards.** Each `assistant.a2ui` payload is checked with the phone's rules before anything renders (`apps/mobile/src/a2ui/core/guard.ts`: no human-only function anywhere, human-only and ID-only components carry only their IDs) and the window's own: only the Refab catalog, only components of that catalog, IDs that match the catalog's pattern, values that are literals or `{"@path"}` bindings to the surface's data model (no function calls). A payload that breaks a rule is not shown at all. The window has a React DOM view for every component of the catalog (`apps/bridge/ui/src/assistant/cards`; the test `every_catalog_card_has_a_web_view` reads the catalog and fails on one without a view):
  - agent cards: `PrinterPicker` (a click on a printer sends the card's action, with its press), `SliceSummary`, `PrintProgress` (its human-only `Cancel` pinned, as on the phone), `DesignPreview` (the design and version read by ID: `GET /v1/designs/{design_id}`, `GET /v1/design-versions/{version_id}`; the facts and sizes in words; the 3D view comes with Projects);
  - human-only cards, filled from the API by their IDs and acting only from a click in this window, through the W-03 press, never through the socket: `ApprovalCard` (`Approve` with `The bed is clear` where required, `Not now`), `CancelJobButton` (asks first), `StopPrinterButton` (the tray's own `stop_printer`), `KillSwitch` (`Stop everything`), `SecureInput` (the window's own password field, to `set_access_code`), `BedClearCard` (G-09: the job and printer read by `jobId`, `The bed is clear` and `Confirm and start`, a click that sends `POST /v1/jobs/{job_id}/bed-clear` through the press), `SettingsCard` (`approval_mode`: the mode in words, `Always ask me` saved by a click, auto-approve greyed until M2, and from M2-06 the section of "Per-printer settings (M2)"; `safety_limits`: the hottest nozzle and bed, saved with the settings' `base_version`; `machine_profile`: the printer page's profile form; any other section points to the printer's page), `ApproveDesignButton` (`POST /v1/design-versions/{version_id}/approve`, shown only for the design's latest built version in review), `CaptureCard` (the design's photo count and state; photos are taken with the phone's camera, so the card says so), `ComputeTierCard` (`GET /v1/compute`, read again every 3 s while detecting: the tier, the GPU, the scan engine; the pin's choices by a click, `PUT /v1/compute/pin`; `Detect again`, `POST /v1/compute/detect`), `ProjectCard` (compact: `GET /v1/projects/{project_id}`, its facts, designs and notes; `Rename` with the name typed in the card, `Archive` or `Unarchive`, `Delete` after a question naming the project and what goes, each note's `Edit` with the text typed in the card and `Delete` after a question, all through `projects.md`'s person routes; Export is in Projects on this PC), `ProjectImportCard` (`GET /v1/files/{file_id}`: the name and size; `Import`, `POST /v1/projects/import` with `{file_id}`).
- **Degraded states.** The page shows `assistant.status`'s `message` as given, and one button: for `no_api_key` with the Anthropic provider, the window's own secret field (`set_model_api_key`: the value goes from the field to Rust to the server, never back, never logged); for `turned_off`, the notice above; otherwise `Assistant settings`, which opens Settings. The composer is shown only while the Assistant can answer and the socket is open.

**Phones & agents.**
- **Phones:**
  - `Turn on phone access` and the network address choice;
  - the pairing QR code with its expiry and `New code`;
  - paired phones (name, paired, last seen) with `Rename` and `Remove`, and each phone's remote access (below).
- **Reach from anywhere** (R-03, as built; ADR-0055, `remote-link.md`, "The Windows app" and "Security requirements"):
  - A switch, off by default, with one muted line: `Your paired phones can reach this PC from any network. Nothing else can.` Turning it on first shows that line again, that it gives no phone access by itself (each phone's `Remote access` does), and that Windows asks for administrator permission for a firewall rule, with `Turn on` (the press) and `Cancel`. Turning it off is the switch's own click.
  - `set_remote_link` `{enabled}` (a press; tray only, no `api` route). On: Rust reads the link's port from `GET /v1/remote-link`, then adds Windows Firewall's inbound rule `Refab remote link: refab-api.exe` (the program `<install>\refab-api.exe`, UDP on that port only, every profile) with one administrator prompt: `cmd.exe` run as administrator deletes any rule of that name and adds it with `netsh advfirewall firewall add rule` (the command line is built in `firewall.rs`, `remote_rule_params`; a path holding `"`, `%`, `^`, `!` or a control character is refused and nothing runs). Only then does it send `POST /v1/remote-link {"enabled": true}` with the tray credential. A declined prompt sends nothing: the switch stays off and says `The administrator prompt was declined, so Reach from anywhere stays off. …`; a rule Windows did not add says so too. Off: the POST with `false` first, so the link closes whatever happens next, then the rule removed with one prompt; a declined prompt leaves the rule and the window says so (nothing answers on the port while the link is off). One prompt at a time, shared with `Fix` (`fix_running`). Off Windows there is no rule and only the POST is sent.
  - The status line under the switch, from `GET /v1/remote-link` (through `api`, a read), read on open, on each new event and every 10 s: `Off. Phones reach this PC only on your local network.`; `Reachable directly (IPv6)` (any `ipv6` address); `Reachable through your router` (a `mapped` address); `Phones connect by hole punching` (an `ipv4` address, NAT not `symmetric`); `Your network may block phones on mobile data (strict NAT and no IPv6)` (`symmetric`, or no address); `Finding this PC's public address…` (no address yet, NAT `unknown`); and `N phones connected remotely now` when any is (`packages/client`, `remoteLinkWords`). A server without the route (`404`) shows `This version of the Refab server cannot reach phones from other networks yet.` and no switch.
  - `Connected remotely now`: each phone with `connected_remotely`, with `Disconnect <name>` (`disconnect_remote_phone`, a press; Rust sends `POST /v1/phones/{phone_id}/disconnect-remote`).
  - Each paired phone's row: with `link_key`, a `Remote access` switch (off for a new phone; `set_phone_remote` `{phone_id, on}`, a press; Rust sends `PATCH /v1/phones/{phone_id}` `{remote}`), `Remote access lapsed after 30 days unused` when `remote_lapsed`, and `Connected remotely` when `connected_remotely`; without `link_key`, `No remote access: pair this phone again to use it away from home.` The phone fields are read from `GET /v1/phones` (absent means false).
  - **Stop everything** also turns the link off: after `POST /v1/kill-switch` answers 2xx (the window's red button and the `KillSwitch` card through `api`, and the tray menu's `Stop everything` through `kill_switch`), Rust sends `POST /v1/remote-link {"enabled": false}` with the tray credential, without a prompt (the rule stays). While the kill switch is on and the link is off, the card says `Stop everything turned Reach from anywhere off. Turn it on again here when you are ready.`; the red button's line reads `Stops all printers, pauses agents and turns Reach from anywhere off`.
  - A supervision-channel `notification` of kind `remote_connected` (the server sends it the first time a phone connects from outside the local network and each time from a new network, "Pixel 8 connected from outside your network") is shown as a Windows notification like every kind; a click opens Phones & agents.
  - Nothing here is reachable from the Assistant: no tool, no card of the catalog and no `api` route changes the link, a phone's remote access or its connections (CLAUDE.md rule 6).
- **Agents:**
  - grants (name, scopes, printers, last used) with `Create`, `Edit` and `Revoke`;
  - as built (G-09): `Create` has `Printers`, `All printers` (the default: the grant has no printer list, `printers: null`) or `Chosen printers`, which shows a tick for each printer the PC knows (by name) and waits for at least one; the grant is created with exactly the ticked printers' IDs. Each grant shows its printers in words: `All printers`, or the names, with an ID the window no longer knows shown as `a removed printer`. The picker is the person's own form and goes with `create_grant`'s press; no agent sets it;
  - a new grant's token, shown once with `Copy`;
  - for each grant, the set-up text for Claude Code, Claude Desktop and other MCP clients, ready to paste (W-04; see "Set-up for agents on the PC" below).
  - `Add to Claude Desktop`: a new grant and a Claude Desktop extension file that holds no token (W-07; see "Add to Claude Desktop" below).
- Everything on this page is tray-only (`safety-policy.md`).

### Set-up for agents on the PC (ADR-0038)
For each grant, ready-made set-up for Claude Code, Claude Desktop and any other MCP client, so an agent on this PC can use Refab with that grant's scopes. This page is tray-only, and so is this text. The agents sign in to their own services, never to Refab, and reach only the local MCP server: over stdio, or Streamable HTTP on 127.0.0.1 (`mcp-tools.md`). Nothing here opens a port or reaches the PC from outside (rule 4); remote connectors (claude.ai on the web, the Claude phone app, ChatGPT) stay out of scope.

**When it is shown.** With the grant's token, once: after `Create`, and after `New token` (`POST /v1/grants`, `POST /v1/grants/{agent_id}/token`). The token appears in the text only then. Afterwards the same text shows `<your token>` in its place, with one line `The token was shown once. Make a new token to fill it in.` and `New token`.

**The values.** The window fills them in from what it knows; none comes from an agent:
- `{exe}`: the full path of `refab-api.exe` in the folder this app is installed in, as Windows reports it, in quotes where the client needs them, and with `\` doubled in JSON;
- `{port}`: the loopback listener's port (`REFAB_LISTEN_ADDR`, default `47100`);
- `{token}`: the grant's token (`rfa.…`).

The stdio command (`{exe} mcp`, with the token in the environment variable `REFAB_AGENT_TOKEN`) and the HTTP address (`http://127.0.0.1:{port}/v1/mcp`) are the MCP server's transports. M3-01 confirmed them (`mcp-tools.md`, "Transports"). The stdio launcher reaches the server on `127.0.0.1:47100` unless `REFAB_LISTEN_ADDR` is set: when the server's loopback port is not 47100, every stdio block below also sets `REFAB_LISTEN_ADDR=127.0.0.1:{port}` in the environment (for Claude Code, a second `--env`; for Claude Desktop, a second `env` entry).

**Tabs** (one per client), each with `Copy` and one muted line saying where it goes:
- **Claude Code**: `Run this in a terminal.`

  ```
  claude mcp add --scope user --transport stdio --env REFAB_AGENT_TOKEN={token} refab -- "{exe}" mcp
  ```
  and, under `Or over HTTP`:
  ```
  claude mcp add --scope user --transport http refab http://127.0.0.1:{port}/v1/mcp --header "Authorization: Bearer {token}"
  ```
- **Claude Desktop**: `Add this to %APPDATA%\Claude\claude_desktop_config.json under "mcpServers", then restart Claude Desktop.` Refab never opens or writes that file itself.

  ```json
  {
    "mcpServers": {
      "refab": {
        "command": "{exe}",
        "args": ["mcp"],
        "env": {"REFAB_AGENT_TOKEN": "{token}"}
      }
    }
  }
  ```
- **Other MCP client**: two blocks. `Command (stdio)`: command `{exe}`, arguments `mcp`, environment `REFAB_AGENT_TOKEN={token}`. `HTTP (Streamable HTTP)`: URL `http://127.0.0.1:{port}/v1/mcp`, header `Authorization: Bearer {token}`. One muted line: `Only works on this PC.`

**Keeping the token safe** (rule 5).
- Refab never writes the token to a file, a log or the clipboard history: `Copy` puts the text on the clipboard marked as excluded from Windows clipboard history and cloud clipboard, and clears it after 60 s if it still holds the text.
- One muted line under each tab: `The client keeps this token in its own settings. Anyone who can read them can use this grant. Revoke it here if you stop using the client.`
- The Assistant, and every other agent, never sees the text or the token: no tool and no card shows it, and the page is tray-only.
- `Add to Claude Desktop` (below) saves a Claude Desktop extension (`.mcpb`) that holds no token; Claude Desktop asks for it in its own secure field.

**Add to Claude Desktop** (W-07, as built; ADR-0038). An optional one-click way to connect Claude Desktop, next to the pasted JSON. Tray-only, like the whole page.
- **The format** (confirmed for W-07 against Anthropic's MCPB repository, github.com/anthropics/mcpb, `MANIFEST.md`, manifest version `0.3`): a `.mcpb` file is a zip archive with `manifest.json` at its root. Claude Desktop opens it (a double-click on the file) and installs the extension. A `user_config` option with `"type": "string"` and `"sensitive": true` is a masked field that Claude Desktop asks for and stores securely itself; `${user_config.<key>}` in `server.mcp_config.env` is replaced with the value when Claude Desktop starts the server. A `required` option that is empty means Claude Desktop does not start the server. So the token goes from the person, through Claude Desktop's own field, into the stdio launcher's environment, and never into the file.
- **Where.** The Agents card has `Add to Claude Desktop`, which opens a panel: one line `Refab saves a Claude Desktop extension and makes an agent token for it. Claude Desktop asks for the token when you add the extension.`, `Name` (filled in with `Claude Desktop`), the scopes as for `Create` (`view` ticked), the primary `Create and save extension…` and `Not now`.
- **`add_to_claude_desktop`** (a press: the panel's submit) takes `{name, scopes, printers}` and no token. In order: Rust opens Windows' save dialog (`Refab.mcpb`, filter `Claude Desktop extension` `*.mcpb`); cancelling creates and writes nothing. It writes the extension through a `.partial` file renamed once complete. Then it makes the grant exactly as `create_grant` does (`POST /v1/grants`); if the server refuses, the file is deleted and the server's refusal shows in its words, so no extension is left without its grant and no grant without its file. It answers `{grant, token, file}` (`file` is the file's name only), and the window shows the token once in the same token box as `Create` (`Copy this token now.`, `Copy` through `copy_secret_text`, `I have copied it`), with the line `Saved <file>. Open it to add Refab to Claude Desktop, and paste this token when Claude Desktop asks for the Refab agent token.` Refab never opens the file, installs the extension or writes Claude Desktop's settings itself.
- **The file** holds `manifest.json` and `icon.png` (the app's 128 × 128 icon), nothing else. The manifest is exactly, with `{exe}`, `{port}` and `{version}` from `install_info` (the same values as the set-up text; `REFAB_LISTEN_ADDR` only when `{port}` is not `47100`):

  ```json
  {
    "manifest_version": "0.3",
    "name": "refab",
    "display_name": "Refab",
    "version": "{version}",
    "description": "Your 3D printers through Refab on this PC. Approvals, Stop and the kill switch stay with you in the Refab app.",
    "author": {"name": "Refab"},
    "license": "MIT",
    "icon": "icon.png",
    "server": {
      "type": "binary",
      "entry_point": "{exe}",
      "mcp_config": {
        "command": "{exe}",
        "args": ["mcp"],
        "env": {"REFAB_AGENT_TOKEN": "${user_config.agent_token}", "REFAB_LISTEN_ADDR": "127.0.0.1:{port}"}
      }
    },
    "tools_generated": true,
    "compatibility": {"platforms": ["win32"]},
    "user_config": {
      "agent_token": {
        "type": "string",
        "title": "Refab agent token",
        "description": "The token Refab showed once on Phones & agents when it saved this extension. Make a new token there if you lost it.",
        "sensitive": true,
        "required": true
      }
    }
  }
  ```
  The server is the installed `refab-api.exe` (`{exe}`, an absolute path), not a copy in the extension: the stdio launcher is a client of the running server (`mcp-tools.md`, "Transports"), so an update of Refab updates what the extension runs, and nothing in the file goes stale but the path. If Refab is moved or reinstalled elsewhere, the person saves the extension again.
- **Never in the file:** the token, the tray credential or any other secret. The command takes no token, and the file is built only from `install_info`'s values and fixed text. The token reaches the web view once, as after `Create`, and is never logged.
- **Not verified on Windows yet:** that Claude Desktop accepts a `binary` extension whose `entry_point` and `command` are an absolute path outside the extension's own folder (the format does not forbid it; its examples use `${__dirname}`). If it does not, the fall-back is the pasted JSON above, and a later package may put a small launcher in the extension instead.

**Activity.**
- The activity log, newest first: time, who (you at the PC, a phone by name, the Assistant, an agent by grant name), what, and the printer or job.
- Filters by who, printer and date. `Export CSV…`.
- No secret ever appears (`safety-policy.md`).

**Settings**, a list of groups on the left:
- **General:** `Start with Windows`, `Keep running when closed`, light, dark or system theme.
- **Assistant** (ADR-0038): the same settings, words and order as the phone's Settings → Assistant (`app-ui.md`): `Model provider` (`Anthropic`, `OpenAI-compatible`, `Off`), `Address`, `Model` with `Choose…`, `API key` (the window's own secret field for the provider's key, `Replace` and `Remove`; the value goes from Rust to the server, never to the web view or a log; the OpenAI-compatible key is saved for the saved address's origin), `Check connection` with its outcome, `Monthly limit` with this month's use (`about` when estimated), `Keep chat for`, and the primary `Save`. With `Off`, one line points to Phones & agents.
- **Printers & safety:** per printer, the approval mode and the safety limits (the same forms as the printer page).
- **Phones & agents:** a link to that page.
- **Slicer:** the installed slicer found (OrcaSlicer or PrusaSlicer, path and version), `Find again`, and `Choose…` to point at it. Refab never downloads one.
- **Scanning:** the detected tier, the GPU, and pinning a lower tier (`photos-to-cad.md`); the engine pack, installed with its version, or `Add the scan engine` with its download size: a person's click downloads it from the release of this version, checks it against the size and SHA-256 built into the app and adds it without an administrator prompt; `Remove the scan engine`, and `Update the scan engine` after an update whose pack differs (ADR-0043; as built below, P1-26).
- **Updates:** the version, `Check now`, `Check for updates daily` (on), and an update waiting with `Install` or `Install when idle` (`releases.md`, "Updates").
- **Data:** the data folder with `Open folder`, `Back up now` (a zip of the database and files, while no job is delivering) and `Restore…` (only with every printer idle; it asks first). The server's side is `jobs-api.md`, "Back-up and restore": the window asks Rust (`back_up`, `restore_backup`), which streams the archive between the file the person chose and the server, and after a restore the tray applies the staged data while it restarts the server.
- **Diagnostics:**
  - the server, bridge and workers, each with its state;
  - `Restart server`, refused while a printer is active;
  - the logs, with secrets already removed;
  - `Save support bundle…`: a zip of logs and versions, with no secrets and no model files.
- **About:** the version, `Open source (MIT)`, `View on GitHub` and `Open-source licences`, which shows the install's `THIRD-PARTY-NOTICES.txt` (`releases.md`, step 5; `docs/licensing.md` item 7) in the window, read-only; `Privacy policy`, the address of `docs/privacy.md` on GitHub; and `Save diagnostics…`, one file for a bug report (M4-01, "Save diagnostics" below).

**As built (W-04): Jobs, Activity, Phones & agents' set-up, Settings.**
- **Jobs** reads `GET /v1/jobs?limit=200` (newest first) and refreshes on each new event. Pills `All`, `Needs your OK`, `Printing`, `Up next`, `Finished` (each with its count) group the job states as the shared client's `JOB_GROUPS` do; a search over the job's and printer's names and, with more than one printer, a printer filter. The table: job, printer, status in words, progress (`42% · 38 min left` from the printer's telemetry while active), material (`Not stated`: the job does not carry it yet) and when it was added. Selecting a job opens the detail panel: status, printer, the file's name (`GET /v1/files/{file_id}`), Home's own approval band (`Approve`, `Not now`, `The bed is clear`) while it waits, the timeline (added, then each activity entry whose subject is the job, read from `GET /v1/activity?printer_id=` and put in words with who did it, then how it ended and why), `Cancel` (asks first: `Cancel <name>` or `Keep it`) while not final, and `Print again` once final. The slicer settings used and `Open in project` are not shown: the job does not carry them yet.
  - `Print a file` (the header's primary, with a printer choice when there is more than one) is the tray's `print_file` command: Rust opens Windows' open dialog (G-code: `.gcode`, `.gco`, `.g`, `.bgcode`; models: `.stl`, `.3mf`, `.obj`, `.step`, `.stp`; at most 256 MiB), uploads it (`POST /v1/files?kind=gcode|mesh|cad&name=`), creates the job (`POST /v1/jobs` `{printer_id, file_id, name}`), waits up to 15 minutes while a model is sliced (`GET /v1/jobs/{job_id}` every 2 s) and asks for approval (`POST /v1/jobs/{job_id}/request-print` `{}`). `Print again` is `print_again`: Rust reads the finished job and does the same with its file, printer and name. The window shows one line: `Benchy is waiting for your OK in Needs your OK.` (or up next, or why it could not be prepared, or the policy's refusal in the server's words). Neither command sends any other request: no approval, bed-clear, settings or secret route is in their code, and a test records every request they send. Dropping a file on the window is not built.
- **Activity** reads `GET /v1/activity` 100 at a time (`Show older` follows `next_before`), newest first: the time (with the day where it changes), who (`whoWord`: you at the PC, a phone by name, the Assistant, an agent by its grant's name, this PC, Refab) and what in words with the printer's name; never an ID. Filters: `Who` (`Everyone`, `You`, `You at the PC`, `Agents and the Assistant`, `This PC`, `Refab`), `Printer`, and `From` and `To` dates (local days, sent as `since` and `until`). `Export CSV…` is the tray's `export_activity`: Rust opens the save dialog (`refab-activity-<date>.csv`), reads every page that matches the same filters (at most 100,000 entries) and writes `time,who_kind,who,action,printer,subject,result,detail` (the server's fields, IDs included; a cell starting with `=`, `+`, `-` or `@` gets a leading `'`), through a `.partial` file renamed once complete.
- **Phones & agents:** each grant that is not revoked has `Set up`, which opens its set-up tabs (`Claude Code`, `Claude Desktop`, `Other MCP client`) with exactly the templates above. `{exe}` and `{port}` come from the tray's `install_info` (the server program's path and the loopback listener's port; no secret). After `Create` and after `New token` the set-up opens with the token in it and the token's own box (`Copy this token now.`); once the person closes that box (`I have copied it`) the token is dropped from the window's state and the text shows `<your token>`, with `The token was shown once. Make a new token to fill it in.` and `New token`. Every `Copy` on this page is the tray's `copy_secret_text`: Rust puts the text on the Windows clipboard with the `ExcludeClipboardContentFromMonitorProcessing`, `CanIncludeInClipboardHistory` (0) and `CanUploadToCloudClipboard` (0) formats, and empties the clipboard after 60 s if nothing was copied since. The web view never writes the clipboard.
- **Settings** is a list of groups on the left and the chosen group on the right:
  - **General:** `Start Refab with Windows`, `Keep Refab running when the window is closed`, and `Like Windows`, `Light`, `Dark`.
  - **Assistant:** as listed above, in app-ui.md's words and order. The form reads `GET /v1/assistant`; choosing a provider, typing an address, a model, the limit or the days changes only the form. `Save` (a press) sends the changed fields with `base_version` (`PATCH /v1/assistant/settings`); a `409 version_conflict` reloads the form with one line. `Choose…` (OpenAI-compatible, once an address is saved) lists `GET /v1/assistant/models`. `Check connection` (a press) is `POST /v1/assistant/check` and shows the outcome's mark (`Works`, `Can't use tools`, `Key refused`, `Can't reach it`) and its message. After a save that changed the provider, address or model, the line `Check the connection for the new settings.` asks for that press: the window sends one request per press, so the check is not run by the save's own press. The key field shows `Set`, `Not set`, `Set for <origin>` or `Enter it again for the new address`; `Enter key` or `Replace` opens the window's own password field, which goes to Rust only: `set_model_api_key` (Anthropic) or `set_openai_compatible_api_key`, where Rust reads the saved address from `GET /v1/assistant`, works out its origin (scheme, lower-case host, port with the default made explicit) and sends `PUT /v1/secrets/openai-compatible-api-key` `{value, origin}`; with no saved address nothing is sent (`Save the address first, then enter its key.`). `Remove` is `remove_model_api_key` (`DELETE /v1/secrets/{name}`, only the two model keys). The field is cleared once sent; no key comes back. `Monthly limit` shows `about 1.2 M of 5 M tokens this month` (`about` when estimated) and, when estimated, `This address doesn't report usage, so Refab estimates it.` With `Off`, one line and `Set up an agent`, which opens Phones & agents.
  - **Printers & safety:** each printer's approval mode in words, and `Approval and limits`, which opens the printer's page where the approval mode and the safety limits are changed. The forms are not repeated here.
  - **Phones & agents:** one line and `Open Phones & agents`.
  - **Slicer** (G-01): one line, Refab uses OrcaSlicer or PrusaSlicer installed on this PC, through its command line, and never downloads one; then the slicer found from `GET /v1/slicer`: its name and version (`OrcaSlicer 2.1.1`), its path, and how it was found in words (`You chose it`, `Found where it is installed`, `Found on the PATH`, `Set for development (REFAB_SLICER_PATH)`), or `No slicer found. Install OrcaSlicer or PrusaSlicer, then Find again.`, or, for a chosen program that no longer answers, `The program you chose does not answer.` `Find again` (a press) is `POST /v1/slicer/find` and shows what it found. `Choose…` (a press) is the tray's `choose_slicer`: Rust opens Windows' open dialog (programs, `.exe`) and sends the picked path to `PUT /v1/slicer` with the tray credential; the web view gets back only the answer. A program that is not a slicer is refused in the server's words (`That program is not OrcaSlicer or PrusaSlicer.`) and nothing changes; cancelling the dialog sends nothing.
  - **Scanning:** the same view as the `ComputeTierCard` (`GET /v1/compute`; the pin and `Detect again`, each a press).
    - **The scan engine** (P1-26; `worker-protocol.md`, "Adding, updating and removing it"), under the card. The tray's read `scan_engine` answers what the build offers (`offered`, `file`, `size` from the built-in values), what is installed (`engines\alicevision\engine.json`'s version, and whether it came from this build's file) and what is happening (the action, its step and bytes so far, or the last outcome's line). The window reads it once, and every second while an action runs.
    - With no pack and a build that offers one: `Add the scan engine` (primary) with its download size (`1.4 GB download`) and one line: it comes from this version's release on GitHub, is checked against the size and SHA-256 built into Refab, and needs no administrator. A press is `add_scan_engine`.
    - While it works: `Downloading… 312 MB of 1.4 GB` with a progress bar, then `Checking…`, `Adding…` (or `Removing…`). Nothing else on the card is greyed.
    - With a pack: `Scan engine <version>` and `Remove the scan engine` (outlined; it asks first: `Remove the scan engine?`, `Scans stay off until it is added again.`, red `Remove` or `Keep it`), a press that is `remove_scan_engine`. When the build offers a pack other than the one installed: `Update the scan engine` (primary) with its size, `update_scan_engine`.
    - In a build without the values (development): with no pack, one line, `This build of Refab does not offer the scan engine. Each release on GitHub has it.`; with one, its version and `Remove the scan engine`.
    - Each outcome is one line: `The scan engine is added.`, `… updated.`, `… removed.`, or why not (`A scan is running. Try again once it is done.`, `The download did not match the scan engine this version of Refab expects, so nothing was added.`, `The Refab server is not running, so nothing was changed.`, `Refab could not reach GitHub: …`). A failure leaves the pack that was there, or none.
  - **Updates:** as before (`releases.md`, "Updates").
  - **Data:** the data folder with `Open folder` (`open_data_folder`: Explorer on the folder); `Back up now` (`back_up`: Rust opens the save dialog with `refab-backup-<date>.zip` and streams `POST /v1/backup` to a `.partial` file renamed once complete; a refusal such as `409 job_delivering` leaves no file); `Restore…`, greyed while any printer is not idle, asks first (`Restore a back-up? Everything here is replaced by it; the data now is kept aside in the data folder.`, `Restore…` or `Keep what is here`); then `restore_backup`: Rust opens the open dialog, streams the archive as the body of `POST /v1/restore`, and on `202` checks the bridge's own view that every printer is idle (`printer_active` otherwise) and asks the supervisor to apply it: the server is stopped while no printer prints, `refab.db` (with `-wal`, `-shm`) and `files\` move to `before-restore-<UTC time>\`, the staged ones move in, `restore\` is removed, and the server starts again. Nothing is moved unless `restore\restore.json` is there; `secrets\`, `bridge\` and `logs\` are never touched.
  - **Diagnostics:** the server's and the bridge's state (as before, with `Pair the bridge`), `Restart server` (`restart_server`: refused with `printer_active` while a printer is busy; the supervisor also waits until none prints), `Save support bundle…` (`save_support_bundle`: the save dialog, then a zip of `versions.json` (the app's version, the OS, the server's and the bridge's state) and the newest 8 MiB of each log file under `logs\`, each line through the log's redaction plus any `Bearer`, `sk-`, `x-api-key:` and `api_key=` value; no other file, so no model or data file), and the log (`Show the log`).
  - **About:** the version, `Open source (MIT)`, the GitHub address and `Open-source licences` (P1-23): one line saying the list is `THIRD-PARTY-NOTICES.txt` in the folder Refab is installed in, and `Show`, which calls the tray's read `third_party_notices` and shows the text in a read-only, scrolling box with `Hide`. Rust reads the file from the install folder (Tauri's resource folder, where the installer puts it; `releases.md`, step 5), at most 32 MiB, and answers `{text}`; the command takes no argument, so it reads no other file. Without the file (a development build) it answers `not_found` and the window says `The licence list is not in this build. Each release has it as THIRD-PARTY-NOTICES.txt.` The window cannot open a browser yet, so the address is text, not a link.
    - `Privacy policy` (M4-01): the address of the policy, `https://github.com/MHughesDev/refab/blob/main/docs/privacy.md`, as text for the same reason. The phone's Settings has the same policy as a link that opens the browser (`app-ui.md`, Settings), and the Play listing names the same address (`docs/store/play-listing.md`).
    - `Diagnostics` (M4-01): one muted line saying what the file holds and that Refab sends it nowhere, and `Save diagnostics…` (outlined), with the outcome line `Saved. Attach the file to your bug report.`, or the refusal in its own words; nothing when the person cancels the dialog. See "Save diagnostics" below.

**Save diagnostics (M4-01, as built).** One file a person saves to attach to a bug report (`docs/support.md`). It is made only here, from Settings › About, by the person's click: not from the phone, and never by an agent or the Assistant (no tool, card or route reaches it but the tray's own command).
- **The command** `save_diagnostics` (with the press of its own button, checked before anything else) opens Windows' save dialog with `refab-diagnostics-<date>.json`; cancelling sends and writes nothing. Then Rust gathers what only the tray knows and sends it to the server's `POST /v1/diagnostics` on 127.0.0.1 with the tray credential, and writes the answer's document, as indented JSON, to a `.partial` file beside the chosen one, renamed once complete. A refusal or a failure leaves no file; an answer that holds the tray credential is never written (`bad_answer`). The command takes no argument, so the web view names no path and no content.
- **What the tray sends** (`apps/bridge/src-tauri/src/diagnostics.rs`): the app's version; Windows' product name, version and build (from the registry, `HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion`); the firewall view of `status` (G-03); the server's and the bridge's state; and the last lines of the tray's log (at most 2,000 read, at most 300 of each kind sent), each through the log's own redaction first and split by where it came from: the server's (its standard error, forwarded with target `refab_api`), the bridge's (the bridge core, its link, gate and drivers) and the tray's own.
- **`POST /v1/diagnostics`** (the server, `services/api/src/diagnostics`): the tray's alone. An agent gets `403 human_only` (the `Person` extractor) and a paired phone `403 tray_only`, both written to the activity log, before the body is read; without a credential, `401`. The body is the tray's facts above (`deny_unknown_fields`). The answer is `200 {diagnostics}`; the server stores nothing and sends nothing anywhere. The document holds:
  - `refab`: the app's and the server's versions; `windows`; `firewall`; `server` and `bridge` (their states);
  - `compute`: the detected, pinned and effective tier, the scan quality, the GPU (maker, name, video memory), the engine pack (installed, name, version, build) and the workers;
  - `printers`: each as `printer 1`, `printer 2`, …, with its driver, its connection's kind (`usb` or `network`, never the port or the address), its state's kind, its firmware and firmware version (from its detected settings) and the `Allow auto-approve` tick; never its name, address or key;
  - `activity`: the latest 200 entries' time, kind (`printer.scan`, `job.approved`, …), actor kind (`person`, `agent`, `bridge`, `system`) and outcome; never who, the subject or the detail;
  - `configuration`: the install's and each printer's resolved settings, and the Assistant's provider, whether an address is set, its model, monthly limit and days kept; every field whose name says it names a person, a place, a file or an address (`name`, `notes`, `location`, `photo`, `tags`, `url`, `host`, `path`, `address`, `user`, `email`, a discovery key, the bed-clear acknowledgment, …) or holds a secret (any `key`, `code`, `token`, `secret`, `password`, `credential`, …) is replaced with `<removed>`;
  - `logs`: `server`, `bridge` and `tray`, the last 500 lines of each, each cut at 2,000 characters.
- **The redaction pass** (`services/api/src/diagnostics/redact.rs`) runs over every string of the document, whichever part it came from, in this order: this install's own names, wherever they appear and in any letter case (printers, paired phones, agent grants, projects, the newest 5,000 files, and the PC's user and computer names; values under 3 characters are left) become `<printer>`, `<phone>`, `<agent>`, `<project>`, `<file>`, `<user>`, `<pc>`; `C:\Users\<name>\AppData\Local` becomes `%LOCALAPPDATA%`, `…\AppData\Roaming` `%APPDATA%` and any other `C:\Users\<name>` `%USERPROFILE%` (with `\`, doubled `\\` or `/`); Refab's credentials (`rft.`, `rfa.`, `rfp.`, `refab://pair`); what the server's log writer masks (bearer and basic values, JWTs, secret keys in `k=v`, `k: v` and `"k":"v"` forms, URL passwords), plus `X-Api-Key:`, `sk-…` keys and any run of 32 or more letters, digits, `_` and `-` holding both a letter and a digit, all `<redacted>`; email addresses `<email>`; every IP address but loopback and `0.0.0.0` `<ip>` (a four-part version number such as `Marlin 2.0.8.2` is kept: a dotted quad directly after a letter, or with a one-digit first part and no three-digit part, outside the private, link-local and shared ranges); file names with an extension Refab stores (`.gcode`, `.stl`, `.3mf`, `.step`, photos, `.refab`, …) `<file>`; and `name.local` hosts `<host>.local`. The pass is idempotent. What it cannot know is a short access code written somewhere without its name; Refab never logs one (rule 5), and the pass is a second guard, not the first.
- **Beside it:** `Save support bundle…` in Settings › Diagnostics (W-04) stays as it was: a zip of the raw log files through the log's redaction, without the server's pass above. `Save diagnostics…` is the one `docs/support.md` asks for.
- **Every command the window may call** (`src/window/command_list.rs`; a press is the control's own, checked by Rust before anything else):
  - reads: `status`, `printers`, `phones`, `grants`, `logs`, `autostart_enabled`, `window_settings`, `pairing_qr`, `project_file`, `update_status`, `install_info`, `third_party_notices`, `scan_engine` (P1-26), `assistant_connect`, and `api` for a read route;
  - with a press: `api` for a route that acts, `assistant_send`, `stop_printer`, `set_access_code`, `add_network_printer`, `set_allow_auto_approve`, `enable_phone_access`, `remove_phone`, `rename_phone`, `create_grant`, `rotate_grant_token`, `revoke_grant`, `set_model_api_key`, `pair_bridge`, `set_autostart`, `set_keep_running`, `quit_app`, `export_project`, `import_project`, `show_in_folder`, `check_for_updates`, `set_update_check_daily`, `install_update`, `install_update_when_idle`, `cancel_update_wait`, `print_file`, `print_again`, `export_activity`, `back_up`, `restore_backup`, `open_data_folder`, `restart_server`, `save_support_bundle`, `set_openai_compatible_api_key`, `remove_model_api_key`, `copy_secret_text`, `add_to_claude_desktop` (W-07, "Add to Claude Desktop"), `add_scan_engine`, `update_scan_engine`, `remove_scan_engine` (P1-26, Settings › Scanning), `fix_firewall` (G-03, Home › This PC), `choose_slicer` (G-01, Settings › Slicer: Rust opens the open dialog and sends `PUT /v1/slicer` `{path}` itself; cancelling sends nothing), `save_diagnostics` (M4-01, Settings › About: the save dialog, then `POST /v1/diagnostics` from Rust; no window route reaches it), `set_remote_link`, `set_phone_remote`, `disconnect_remote_phone` (R-03, Phones & agents › Reach from anywhere; no window route reaches them).
  - W-04 added these routes to `api`: `GET /v1/assistant/models` (a read), `PATCH /v1/assistant/settings` and `POST /v1/assistant/check` (each a press; `app-socket.md`). `POST /v1/jobs`, `request-print`, the secrets, phones, pairing and grants routes stay out of `api`.
  - G-01 added these routes to `api`: `PATCH /v1/printers/{printer_id}` (Rename, a press), `GET /v1/slicer` (a read) and `POST /v1/slicer/find` (`Find again`, a press). `PUT /v1/slicer` stays out of `api`: the web view never names a program; only `choose_slicer` sends it, with the path from the dialog.

## Design
The same principles, words, status marks and colour tokens as the phone (`app-ui.md`, "Design"). The window adds visibility:
- **Type:** 12 (meta), 13 (tables, secondary), 14 (body), 18 (section), 24 (page title), 28 (big numbers). System font (Segoe UI Variable); weights 400 and 600.
- **Layout:** an 8 px grid; cards with 16 px corners and hairlines; tables with 44 px rows and hairline dividers; the sidebar's active item with a soft fill.
- **Content:** numbers, units and sources shown in full. Still no IDs, state names or codes in the text; IDs appear only in Diagnostics and in copied support text.
- **Colour:** red only for Stop, `Stop everything`, `Remove printer` and other deletions. One primary action per page, top right.
- **Theme:** follows Windows' light or dark setting unless chosen.
- **Accessibility:** every control is reachable by keyboard with a visible focus ring; text meets 4.5:1; every icon has a label.
- **Reference screens:** `docs/design/app-screens/Desktop*.dc.html`. Where they differ from this text, this text wins.

## What the window never does
- It never approves, ticks bed-clear or resumes after a fault without the person's own click on that control.
- It never offers a raw G-code console or any command outside the M1-18 controls.
- It never sends a secret to the web view, a log or the Assistant.
- It never lets an agent or the Assistant reach its commands.
- It never listens on any port.
- It never installs an update while a printer is active.

## Parity
Everything the phone can do, the window can do, apart from scanning a QR code with a camera.

The window adds:
- the tray-only actions (pairing, phones, grants, the auto-approve tick);
- `Print a file` and `Print again`;
- the temperature chart, the activity filters and CSV export;
- back-up and restore, diagnostics and updates.

Each of these either calls a route the server already has, or comes with its spec change first.

The window's actions from ADR-0037 and their way from the chat (as in `app-ui.md`, "Parity with the chat"). No package builds them in the window yet; the orchestrator assigns one:

| In the window | From the chat |
|---|---|
| Add a network printer, found or by its address (M2-04) | `scan_for_printers`, `add_printer` for a found printer that needs no key; an address or a key: not from the chat |
| Auto-approve: mode, limits, acknowledgment, renew, turn off (M2-06) | `request_settings_change` places `SettingsCard` (`approval_mode`) |
| The `Allow auto-approve` tick (M2-06) | Not from the chat: tray only |
| See a printer's logbook, filtered, with questions and reminders (unassigned) | `get_printer_log` |
| Log a change (unassigned) | `log_printer_event`, with `update_printer_setup` for the set-up it changed |
| Answer a `Did you…?` question (unassigned) | `log_printer_event` (`answer`) |
| Undo a change the Assistant made (unassigned) | `update_printer_setup` (the earlier values, read with `get_printer_log`) |
| Confirm a value the Assistant set (unassigned) | `request_settings_change` places `SettingsCard` (`proposal`) with the value as it is |
| Save or dismiss a suggested change (unassigned) | `request_settings_change` places `SettingsCard` (`proposal`) |
| Edit or delete any logbook entry (unassigned) | Not from the chat: an agent corrects only its own entries and deletes none |

The window's actions from ADR-0038 and their way from the chat (W-04 builds them in the window). The Assistant only prepares a change, for the person's click; it never picks the provider, the address or the model itself:

| In the window | From the chat |
|---|---|
| Choose the model provider (W-04) | `request_settings_change` (`assistant.provider`) places `SettingsCard` (`proposal`) |
| Set the address (W-04) | `request_settings_change` (`assistant.base_url`) places `SettingsCard` (`proposal`) |
| Set the model, or pick one the address lists (W-04) | `request_settings_change` (`assistant.model`) places `SettingsCard` (`proposal`) |
| Set the monthly limit and how long the chat is kept (W-04) | `request_settings_change` (`assistant.monthly_cap_tokens`, `assistant.retention_days`) places `SettingsCard` (`proposal`) |
| Check connection (W-04) | `SettingsCard` (`assistant`) or (`proposal`): `Check connection` in the card, the person's click |
| See this month's usage and whether it is estimated (W-04) | `SettingsCard` (`assistant`) |

Not from the chat: entering, replacing or removing either model API key (only the window's own secret field, or the phone's Settings → Assistant); the set-up text for agents on the PC and its token (tray-only, like grants).

A test lists the window's commands and fails on any that has no route in `jobs-api.md`, `printers-api.md`, `projects.md`, `safety-policy.md` or this spec.

## Tests
- The web view has no access to the tray credential, the access codes or the API key (the build's command list and an IPC scan).
- Human-only commands refuse a call without user activation; Stop, the kill switch, Approve, Not now, Cancel, Remove and the auto-approve tick each have a test, and from ADR-0037 so do Undo, `Is this right?` `Yes`, a proposal's `Save` and `Not now`, and the logbook's add, edit, delete and answer.
- `Print a file` creates the job and asks for approval, and the job waits in `Needs your OK`. No code path approves.
- Closing the window keeps the server and bridge running. `Quit Refab` asks while a printer is active.
- The CSP and capability file allow only the bundled origin and the listed commands.
- The printer page shows every profile value with its source. The auto-approve tick is off, needs a click, and is greyed until M2. From M2-06: `allow_auto_approve_tick_needs_a_click` (live, off by default, only a person's click changes it, reported to the server read-only), `auto_approve_ack_needs_its_own_tick` (`Save` waits for it; the change carries the mode, the limits and the acknowledgment together), `network_key_never_reaches_the_web_view` (the IPC scan covers the add and `Replace API key`).
- No rendered text shows an ID, state name or code outside Diagnostics (each page in each state).
- Light and dark render. Every control is keyboard reachable.
- ADR-0038: the model API keys go from the window's secret field to the server without entering the web view (the IPC scan above covers both); `Save` and `Check connection` in Settings › Assistant are clicks; with `Off`, the Assistant page shows `Set up an agent` and no composer.
- W-06, the Assistant page: `every_catalog_card_has_a_web_view` (reads the Refab catalog; fails on a component without a web view, or a view without a component); `human_only_cards_need_a_click` (each human-only card acts on nothing by itself or on a script's click, and on a person's click sends exactly its own command or route, with the press, never on the socket); `no_key_shows_secret_field` (with `no_api_key` and the Anthropic provider, the key's own field and no composer; the key reaches only `set_model_api_key`); and in Rust (`tests/assistant.rs`) the socket held with the tray credential, frames never queued or replayed, the window's frames checked, and nothing of it logged.
- W-04: `print_a_file_creates_job_and_waits_for_approval` and `print_again_uses_same_file_and_printer` (in Rust against a stand-in server that records every request, and in the window), `phones_and_grants_tray_only` (`tests/window.rs`: every phones, pairing, grants and key command takes its own press; no `api` route reaches those routes or the secrets; `install_info` holds no secret), `support_bundle_has_no_secrets` (credentials, tokens, pairing payloads and API keys in the logs are not in the bundle), `agent_setup_text_shows_token_only_once`, `assistant_provider_change_needs_a_click`; on the server, `activity_route_is_person_only_and_has_no_secrets`, `backup_refused_while_delivering` and `restore_refused_unless_every_printer_idle` (`jobs-api.md`).
- `agent_setup_text_matches_spec`: for a new grant, each tab's text is exactly the template above with `{exe}`, `{port}` and `{token}` filled in, and the JSON block parses; once the token was shown, the text shows `<your token>`; no file Refab writes, no log and no activity entry holds the token.
- W-07, `Add to Claude Desktop`: `extension_file_holds_no_secret` (the saved file, its every entry and the captured TRACE log hold neither the token the server made nor the tray credential; the manifest's token is exactly `${user_config.agent_token}`, `sensitive` and `required`), `extension_starts_stdio_server_with_entered_token` (the manifest's `mcp_config`, with Claude Desktop's substitution of an entered token, starts the stdio launcher, whose request reaches the server's `/v1/mcp` on 127.0.0.1 with that token as the bearer), `add_to_claude_desktop_is_tray_only` (in Rust: a window command with its own press, no `api` route; a cancelled dialog or a refused grant leaves no file; in the window: only a person's submit sends it).
- P1-26, Settings › Scanning (Rust, `src/engine_pack` and `tests/engine_pack.rs`, against a temporary install folder, a local HTTP server and a stand-in server): `engine_pack_download_checks_size_and_sha256_before_opening` (a wrong size, a wrong SHA-256 or a cut-off download leaves nothing in `engines\`), `engine_pack_url_is_this_versions_release_only`, `engine_pack_with_an_unlisted_program_is_refused`, `engine_pack_not_built_by_refab_is_refused`, `engine_pack_moves_into_place_atomically`, `engine_pack_never_changes_while_a_scan_runs` (here, and on the server against a running scan), `add_remove_and_update_need_a_press`, `development_build_offers_no_download`; in the window, `scanning_settings_show_add_with_its_size`.
- R-03, Reach from anywhere: in Rust (`tests/remote_link.rs`), `switch_on_adds_the_rule_then_turns_the_link_on`, `switch_on_declined_prompt_leaves_it_off` (declined, not added, not started: nothing sent), `switch_off_turns_the_link_off_then_removes_the_rule` (the POST first; a declined removal leaves a note; a refused POST leaves the rule alone), `switch_without_windows_firewall_or_server`, `one_prompt_at_a_time`, `remote_link_controls_are_tray_only_and_need_a_press`, `stop_everything_turns_the_link_off`, `phone_rows_read_the_link_fields`, `uninstall_removes_the_remote_rule`; in `firewall.rs`, `remote_rule_add_command_line`, `remote_rule_remove_command_line` and `remote_rule_refuses_what_cmd_would_read`; in `channel.rs`, `reads_a_remote_connected_notification`; in the window (`test/remote-link.test.tsx`), `reach_switch_turns_on_after_saying_what_it_does`, `reach_switch_turns_off_at_once_and_says_what_happened_to_the_rule`, `reach_switch_declined_prompt_stays_off_and_says_why`, `reach_status_line_in_plain_words`, `reach_says_when_the_server_cannot_yet`, `connected_phones_listed_with_disconnect`, `stop_everything_shows_the_link_off`, `phone_rows_show_remote_access_and_connected` and `remote_link_is_never_reachable_from_the_chat`; in `packages/client` (`test/remote-link.test.ts`), the two routes, the refusal and each status line.
- G-03, the firewall (ADR-0048): in Rust (`tests/firewall.rs`, against a stand-in for the server program), `fix_needs_a_press` (`fix_firewall` is listed, allowed and registered, checks its own press before it runs anything, is called from the shell only, and no window route reaches it), `Fix` running the elevated `add` once and reading the status again (allowed, declined, still missing, not started, and a second `Fix` while the prompt is up refused), and off Windows nothing run; in the window (`test/firewall.test.tsx`), `this_pc_shows_the_firewall_line_and_fix` (the line for each state; `Fix` only when a rule is missing or wrong, sent only on a click, the tray's words after it), and `pairing_panel_says_why_phones_cannot_connect`. G-06 (`test/g06.test.tsx`): `this_pc_falls_back_to_the_servers_firewall` (the server's `firewall` shows only while the tray's read has not answered), `compute_tier_card_shows_the_firewall_line`, `projects_grid_marks_needs_attention` and `project_page_says_what_to_do` (the mark and the words, the name from the refusal, `Try again` reads again).
- M4-01, Settings › About: on the server (`services/api/src/diagnostics/tests.rs`), `diagnostics_contain_no_secret_or_personal_value` (a corpus of every key and token shape Refab stores or passes, the tray, phone and agent credentials, the pairing payload, Anthropic and OpenAI-style keys, Moonraker and OctoPrint keys, access codes, JWTs, bearer values, URL passwords, Windows paths with a user name in each spelling, private, link-local, shared and public IPv4 and IPv6 addresses, email addresses, `.local` hosts, and the names of printers, phones, grants, projects and files, in the logs, the settings and the tray's facts: none is in the answer in any letter case, and what the file is for is still there), `diagnostics_route_is_tray_only` (an agent `human_only`, a phone `tray_only`, both logged; no credential `401`; no `GET`; an unknown field refused), `diagnostics_keep_only_the_last_lines`, and one unit test per redaction rule; in Rust (`apps/bridge/src-tauri/tests/diagnostics.rs`), `save_diagnostics_needs_a_press` (listed, allowed, registered, the press checked before the dialog and the dialog before anything is read or sent, only the shell's command saves, no window route reaches it) and the file is exactly the server's document or nothing (a refusal, a leaked credential, a bad answer); in the window (`test/diagnostics.test.tsx`), `about_save_diagnostics_needs_a_click`, `about_save_diagnostics_cancelled_or_refused`, `about_shows_the_privacy_policy` and `only_about_calls_save_diagnostics`.
- P1-23, Settings › About: `third_party_notices_reads_the_install_file` (Rust: the text of `THIRD-PARTY-NOTICES.txt` in the resource folder; `not_found` without it; a file over 32 MiB refused) and `about_shows_the_notices` (the window: `Show` reads the notices once and shows them read-only; without the file, the line saying where they are).
