# W-11 · Automatic upkeep and fewer settings

**Milestone:** W · **Status:** to do · **Depends on:** ADR-0060

## Goal
Build ADR-0060 exactly (its ten items). Read CLAUDE.md, ADR-0028, 0033, 0045, 0055, 0058, 0060, W-05, P1-26, `docs/specs/desktop-app.md`, `app-ui.md`, `configuration.md`, `remote-link.md`, `safety-policy.md` ("Pairing a phone"). Specs first, in their own commit.

1. **Updates** install by themselves when all printers are idle, no job waiting and no approval pending (`bridge.auto_update`, default on), with W-05's signed updater; activity log entry. Settings › Updates becomes a status line.
2. **Daily backup** (`backups.auto` default on, 7 kept) using the existing back-up code, scheduled by the server or tray; migration if needed is `0018_…` (W-10 uses 0017).
3. **Scan engine** downloads on first need (scan or design), progress reported to whoever asked; Settings shows status and Remove.
4. **Slicer** found at every start and before each slice (`POST /v1/slicer/find` logic); Settings shows it or a link to OrcaSlicer's site. Never download or bundle a slicer.
5. **Remote link:** every pairing code carries `remote` (default on, also from Phones & agents' New code). Replace the 30-day lapse with "not connected for 30 days". Per-phone "Away from home" lives in each phone's row (tray-only). Update `remote-link.md` and tests.
6. **Phone pairing:** no name field; the phone sends its device model; the server dedupes names.
7. **Auto-add network printers that need no key** (Moonraker without a key): `printers.auto_add_usb` → `printers.auto_add` (migrate the value); still read-only detection; limits wait for "Looks right", shown as one button on the welcome screen and the printer card.
8. **Assistant:** without a key, a calm "Use Claude on this PC, or add a key" state (Windows and phone); saving a key runs Check connection at once; provider, address, model, monthly limit, chat retention go under "Advanced" (collapsed).
9. **Settings page** (Windows `SettingsPage` in pages/Other.tsx, phone Settings.ts): exactly ADR-0060 item 9's list. Remove Start with Windows, Keep running (both stay on), Theme (follow Windows), Check daily, Install/Install when idle, Back up now, the always-shown Pair the bridge, and the dead `KillSwitch` in components/Settings.tsx. Add a row "Agent access" that links to Phones & agents (W-10 builds the switch itself).
10. **Silent install** writes the Claude-on-this-PC choice `on` (hooks.nsh).

**Tests** for each item: updates wait while a printer prints / a job waits / an approval is pending and install when idle; the backup runs daily and keeps 7; the engine download starts on first need only; slicer found at start; pairing from Phones & agents is remote by default; inactivity lapse; no name field and dedupe; network auto-add only for keyless printers, never moves/heats, limits stay unknown until Looks right; Assistant no-key state and automatic check; Settings shows only the listed sections; silent install choice.

## Owns
- services/api/** for updates, backups, workers/scan engine, slicer, remote, pairing, fleet auto-add, assistant settings, migration 0018
- apps/bridge/src-tauri (updater, settings, hooks.nsh, tray) except grant/W-07 commands; apps/bridge/ui: Settings page in pages/Other.tsx, components/Settings.tsx, AssistantSettings.tsx, Updates.tsx, ScanEngine.tsx, Slicer.tsx, Phones.tsx, RemoteLink.tsx, Welcome.tsx, Status.tsx, AddPrinter
- apps/mobile: PairingScreen, AssistantSettings, Settings.ts (not W-10's Agent access line)
- docs/specs/desktop-app.md (all but Phones & agents' agent part), app-ui.md, configuration.md (not Agent grants), remote-link.md, safety-policy.md (pairing), docs/plan/hardware-test-install.md

## Must not touch
- Accepted ADRs, CLAUDE.md; approvals, bed-clear, gate, auto-approve, kill switch, Stop; packages/link wire format
- W-10's areas (grants, scopes, tools, policy scope checks, Grants/AgentSetup/AddToClaudeDesktop/ClaudeOnThisPc, ConnectionsPage)

## Done when (proof)
- [ ] `cargo test` for touched crates, clippy -D warnings, fmt, UI and mobile tests pass (name the new ones)
