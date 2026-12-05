# Automatic upkeep and fewer settings

## Status
Accepted (2026-12-05), by the owner's decision: "find other initialization steps that could be just automated without any user input… a very minimal install and setup." Amends ADR-0028 (backups by hand), W-05 (updates installed by a press), ADR-0055 (each phone's remote access lapses after 30 days and is switched per phone), ADR-0058, P1-26 (the scan engine added by a press) and the Settings layout in `desktop-app.md`. Rules 1–6 unchanged.

## Decision Outcome
Upkeep happens by itself; the settings that remain are the ones a person may truly want to change.
1. **Updates install by themselves** when every printer is idle and no job is waiting (the existing `bridge.auto_update`, default on, wired to W-05's signed updater; never mid-print, never during an approval). Settings shows the version and "Up to date" or "Updating when the printers are idle".
2. **Daily automatic backup**, kept 7 days, in the data folder (`backups.auto`, default on). Settings › Data keeps Open folder and Restore.
3. **The scan engine downloads by itself** the first time a scan or design needs it (with progress where it was asked for), on any network; Settings shows its state with Remove. (Its size and hash are already pinned, P1-26.)
4. **The slicer is found by itself** at every start and before each slice; Settings shows the one found or a link to OrcaSlicer's site (Refab never downloads an AGPL slicer).
5. **Phones: reach from anywhere follows one switch.** Every pairing code (welcome screen or Phones & agents) carries the away-from-home tick (default on). Remote access no longer lapses after 30 days; a phone not connected for 30 days loses it (re-pairing or the phone's row restores it). The per-phone switch moves into each phone's row as "Away from home" (still tray-only).
6. **Phone pairing has no name field**: the phone sends its device model ("Pixel 8"); rename later.
7. **Network printers that need no key are added by themselves** like USB printers (`printers.auto_add_usb` becomes `printers.auto_add`); their temperature limits still wait for a person's "Looks right" (ADR-0033/0045), shown as one button on the welcome screen and the printer card.
8. **The Assistant needs only a key.** Without one it says "Use Claude on this PC, or add a key" (not an error). Saving a key checks the connection at once. Provider, address, model, monthly limit and chat retention move under "Advanced".
9. **Settings shrinks** to: Agent access (ADR-0059), Assistant (key + Advanced), Printers (auto-add switch), Phones (link), Slicer (status), Scanning (status), Updates (status), Data (open, restore), About (version, licences, support bundle, log, restart server). Gone from the UI: Start with Windows and Keep running (always on; Quit from the tray), Theme (follows Windows), Check for updates daily, Install/Install when idle, Back up now, the manual "Pair the bridge" (shown only if pairing failed), the unused KillSwitch component.
10. **A silent install** (`/S`) connects Claude on this PC too, like the interactive default.

### Consequences
- Good: after install a person scans one QR code and confirms each printer once; everything else keeps itself up to date.
- Bad: updates and the scan engine use the network without asking. Mitigated: never mid-print, signed and hash-checked, visible in Settings and the activity log.
- Neutral: settings removed from the UI keep their stored values and defaults.

## More Information
`desktop-app.md`, `app-ui.md`, `configuration.md`, `remote-link.md`, `safety-policy.md` (pairing). Work package W-11.
