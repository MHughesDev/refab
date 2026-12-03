# M4-01 · Support diagnostics, the privacy policy for M2 and P1, and the Play listing and Data safety answers

**Milestone:** M4 · **Status:** planned · **Depends on:** M1, P1, W as merged; M2-01 (specs)

## Goal
The launch-readiness pieces that need no owner decision:
1. **Support diagnostics.** A person can save one diagnostics file to send with a bug report, from the window (Settings › About › `Save diagnostics…`, a press, then a save dialog) and nowhere else (not the phone, never an agent). It holds: Refab's version, Windows version, the compute tier and engine pack version, the firewall status, each printer's driver, connection state and firmware (no address, no key), the last N lines of the server, bridge and tray logs, recent activity log entries' kinds and outcomes, and the configuration with every secret and every human-identifying value removed (no keys, tokens, access codes, phone names, file names, the person's text, chat content, photos, IP addresses, or the PC's user name in paths: `%LOCALAPPDATA%` instead). A redaction pass with a test corpus (keys of every shape we store, tokens, Windows paths with a user name, private IPs, email addresses) and a test that the output contains none of them. It is written to a file the person chooses; nothing is sent anywhere. Document it in desktop-app.md and in a short `docs/support.md` (how to report a bug, what the file holds).
2. **The privacy policy** (`docs/privacy.md`) brought up to date: network printers (the PC talks to printers on your local network; one mDNS lookup when you scan; the printer's key is stored encrypted on the PC), the engine pack download from GitHub (a person's click, nothing about the person), photos for Photos → CAD stay on the PC, the diagnostics file (only when you save it, you choose where, nothing sent). Keep it short and plain. Add the policy's URL plan (the GitHub file, linked from the app's About on phone and PC: check both Abouts link to it; add the link if missing).
3. **Google Play listing and Data safety.** `docs/store/play-listing.md`: app name, short description (80 chars), full description (4000 chars max, plain, honest: a local app that needs the Refab Windows app on your PC; no cloud, no account), what screenshots to take (list of screens), category, contact. `docs/store/data-safety.md`: the answers for Play's Data safety form, each with its reason from the code (data collected: none sent to the developer; data shared: the Assistant's conversation goes to the model provider the user chose, which Google counts as "shared"? Decide from Google's definitions as you understand them and state your reasoning and any uncertainty for the owner), permissions the APK declares (camera, local network, notifications) and why. Check `apps/mobile/app.json`/the Android manifest for declared permissions and list any that are not needed.

## Owns (may create and change)
- services/api/src/diagnostics/** (new) and its route line (person-only, tray only), apps/bridge/src-tauri/** (the save dialog command, press-checked; reading the tray's own logs), apps/bridge/ui/** (Settings › About)
- apps/mobile/src/** (only the About link to the privacy policy)
- docs/privacy.md, docs/support.md (new), docs/store/** (new), docs/specs/desktop-app.md (About, as built), docs/release-checklist.md (store items)

## Must not touch
- Safety, approval or permission code; M2 code (M2-04, M2-06 run in parallel: keep UI changes to Settings › About)
- Accepted ADRs

## Done when (proof)
- [ ] `diagnostics_contain_no_secret_or_personal_value` (the corpus test), `diagnostics_route_is_tray_only`, `save_diagnostics_needs_a_press`
- [ ] vitest for About's `Save diagnostics…`
- [ ] privacy.md, support.md, store/play-listing.md, store/data-safety.md written; the full description under 4000 characters (a test or a script check)
- [ ] `just check` passes; no new warnings
