# The data folder is `%LOCALAPPDATA%\Refab Data`, not the install folder

## Status
Accepted (2026-12-03). The owner gave the orchestrator authority for decisions like this one. Amends ADR-0028 (where the data folder is: it named `%LOCALAPPDATA%\Refab`) and corrects ADR-0036 (the per-user install folder is `%LOCALAPPDATA%\Refab`, not `%LOCALAPPDATA%\Programs\Refab`).

## Context and Problem Statement
The tray installer is Tauri's NSIS installer in `currentUser` mode. Its template sets the default install folder to `$LOCALAPPDATA\${PRODUCTNAME}`: `%LOCALAPPDATA%\Refab`. ADR-0036 and `releases.md` said `%LOCALAPPDATA%\Programs\Refab`; that was wrong.

The data folder (ADR-0028; `REFAB_DATA_DIR`, `worker-protocol.md`) defaults to `%LOCALAPPDATA%\Refab` as well, in the server (`app_config.rs`) and the tray (`shell/mod.rs`). So the program and the person's data share one folder: `refab-bridge.exe`, `refab-api.exe`, `uninstall.exe` and `workers\` sit beside `refab.db`, `files\`, `secrets\`, `bridge\`, `logs\` and `work\`.

What that does today, read from Tauri's installer template:
- An **update** writes only the files it installs; none has the name of a data file. Nothing is overwritten.
- An **uninstall** deletes only the files it installed, by name, then removes folders only if they are empty. The data survives, but the folder stays behind with the data in it, where a person tidying up after an uninstall deletes "the leftover Refab folder" and their data with it. Its "Delete the application data" box removes `%LOCALAPPDATA%\ai.refab.tray` (the window's WebView data), not Refab's data.
- Everything else that cleans the install folder has to know which names are data: the engine pack's folder, which uninstall is to remove (ADR-0043), and any later folder the installer adds. A name added to either side can collide with the other (`work\` and `workers\` already sit side by side).
- Settings › Data's `Open folder` shows the program files among the data, and Windows' size for Refab counts the data.

No data has been lost this way, but the overlap makes every later change to the installer or the data layout a risk to the data.

## Decision Drivers
- Nothing an install, update or uninstall does can reach the data (`releases.md`: the data folder is never touched).
- An existing install keeps its data, with nothing for the person to do.
- One plain path to show and to back up.

## Considered Options
1. **A data folder beside the install folder: `%LOCALAPPDATA%\Refab Data`, with a one-time move of an existing install's data** (chosen).
2. `%LOCALAPPDATA%\Refab\data`, inside the install folder: separate names, but deleting the leftover install folder after an uninstall still deletes the data.
3. Move the install folder instead (for example to `%LOCALAPPDATA%\Programs\Refab`): needs our own installer template, and an update would install into a second folder, leaving the first with the firewall rules (ADR-0042) pointing at it.
4. Keep the shared folder: every later installer change has to be checked against the data's names.

## Decision Outcome
Chosen: option 1.
- The default data folder is `%LOCALAPPDATA%\Refab Data` in the server (`REFAB_DATA_DIR` unset) and in the tray. `REFAB_DATA_DIR` still overrides it for development.
- **The move.** At start, before it opens its log or starts the server, the tray moves an earlier install's data from `%LOCALAPPDATA%\Refab` into `%LOCALAPPDATA%\Refab Data`: only the names Refab's data uses (`refab.db` with `-wal`, `-shm` and `-journal`, `files`, `secrets`, `bridge`, `logs`, `work`, `slicing`, `backup-work`, `restore`, `before-restore-*`, `updater.json`), never a program file or `workers\` or `engines\`. Each is a rename on the same disk. It is all or nothing: if one cannot move (a file in use), the ones moved go back, the tray uses the old folder for this run, logs one line and tries again at the next start. A name already present in the new folder is never overwritten; the old one stays where it is and the log says so.
- Uninstall says where the data is and that it is kept (`releases.md`).

### Consequences
- Good: installs, updates and uninstalls touch only the install folder; data has its own folder that nothing in the installer names.
- Good: existing installs move their data once, without asking.
- Bad: two folders under `%LOCALAPPDATA%` instead of one.
- Neutral: a data folder chosen by `REFAB_DATA_DIR` is used as it is; nothing is moved.

## More Information
- `apps/bridge/src-tauri/src/data_folder.rs` (the default and the move, with tests), `services/api/src/app_config.rs` (the server's default), `apps/bridge/src-tauri/windows/hooks.nsh` (the uninstaller's line).
- `docs/specs/releases.md` ("For the user", "Updates" › Data), `worker-protocol.md` ("Job folder"), `supervision-channel.md`, `projects.md`.
