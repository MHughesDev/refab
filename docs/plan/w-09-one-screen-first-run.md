# W-09 · One-screen first run: install, scan one code, print

**Milestone:** W · **Status:** to do · **Depends on:** ADR-0058, W-08 (merged first)

## Goal
Build ADR-0058 exactly. Read CLAUDE.md, ADR-0028, ADR-0048, ADR-0055, ADR-0057, ADR-0058, `docs/specs/desktop-app.md`, `safety-policy.md` ("Two listeners", "Pairing a phone"), `remote-link.md` ("The Windows app"), and `apps/bridge/` (tray, UI, installer) first. Specs first, in the same change.

1. **Specs:** `desktop-app.md` gets a "First run" section (the welcome screen, its six parts); `safety-policy.md` says phone access turns on at first start on the default-route private address and pairing stays QR-only; `remote-link.md` says the installer adds the UDP rule and the welcome screen's tick (default on, tray only) turns the link on and gives that phone remote access at pairing; `app-ui.md` shows "Away from home: on" after pairing; `configuration.md` for any new setting (`first_run.done`, `printers.auto_add_usb` default true, human-only).
2. **Server (`services/api`):**
   - At first start, turn on the LAN listener on the default route's private address (RFC 1918 / ULA; never a public one, rule 4). No private address → stays off, tray shows why.
   - Pairing session from the tray takes `remote: bool`; on claim with `remote` true, turn the remote link on and set the phone's remote access (30-day lapse as today), all in one step, recorded in the activity log. Tray-only route (`403 tray_only` for phones, `403 human_only` for agents); never a tool.
   - USB auto-add: when a new serial device is detected and `printers.auto_add_usb` is on, run the existing read-only detection (idle rule, no motion/heat/G-code beyond what Add printer already sends) and add it named by its reported model (dedupe "Ender-3 V2 Neo (2)"), emitting a `printer_added` notice. Never auto-add network printers.
3. **Installer (`apps/bridge` installer):** add the link's UDP 47102 inbound rule with the existing elevated firewall step (private and public profiles as the link spec needs). Nothing listens until the link is on.
4. **Windows app (`apps/bridge` UI):** the Welcome screen on first open (and "Set up" on Home): QR already shown, address menu "Wrong network?", the tick "Also let this phone reach Refab away from home" (on), live list of found printers with "Added … Rename" and network ones with "Add" + code, Claude apps found (ADR-0057's status), optional API key field with Skip, Done. Plain words, one screen, no step requires anything.
5. **Phone (`apps/mobile`):** after pairing with remote on, set up the link automatically (no extra tap) and show "Away from home: on".
6. **Tests:** first-start listener choice (private only; public address never chosen; none → off); pairing with `remote` turns on link + phone access, without it doesn't; agent/phone cannot call the tray-only route; USB auto-add adds once, names by model, never sends motion/heat, skips a busy printer, skips network printers; installer rule script test; UI tests for the welcome screen; mobile test for the automatic link set-up.

## Owns
- apps/bridge/**, services/api/**, apps/mobile/** (pairing flow and link start only), packages/client/**
- docs/specs/desktop-app.md, safety-policy.md, remote-link.md, app-ui.md, configuration.md, docs/plan/hardware-test-install.md (the shorter set-up)

## Must not touch
- Accepted ADRs, CLAUDE.md, packages/link/**, approvals, the gate, auto-approve, kill switch

## Done when (proof)
- [ ] `just check` passes; `cargo test -p refab-api`, bridge and mobile tests pass (name the new ones); clippy clean
- [ ] A fresh install in a test profile shows the QR without any click, and a simulated USB printer appears added
