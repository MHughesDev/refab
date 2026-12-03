# G-03 · The server's private-network firewall rule in the same administrator prompt, and the firewall status

**Milestone:** M1 gaps · **Status:** planned · **Depends on:** P1-22 (the workers' firewall rules, ADR-0042)

## Goal
ADR-0032 says the installer adds an inbound rule for the server; nothing does (ADR-0042 notes it). Today the phone can reach the PC only after the person accepts Windows' own prompt, which may offer Public networks too. Add, in the same single administrator prompt P1-22 built (ADR-0042), one inbound rule for `refab-api.exe`, TCP on the LAN listener's port, **Private profile only**, local subnet as the remote addresses, never Public or Domain (rule 4), removed on uninstall (not during an update). If the person declines the prompt, everything else still works on the PC and the phone pairing screen says why the phone cannot connect and how to allow it. Add the firewall status (each rule present and correct, or missing, or not checkable) to `GET /v1/compute` or, better, a `firewall` object in the PC status the window's Home → This PC reads, and show it there with a `Fix` button that runs the one administrator prompt again (a press, tray only).

Write a short ADR that supersedes the inbound-rule sentence of ADR-0032 / extends ADR-0042 (do not edit them), stating the profile, scope, port and removal.

## Owns (may create and change)
- services/api/src/workers/firewall*.rs and firewall/** (add the server rule to the rule set and the status check)
- apps/bridge/src-tauri/** (the NSIS hooks and the elevated helper P1-22 built; the `Fix` command, press-checked)
- apps/bridge/ui/** (Home → This PC firewall line and Fix; the pairing panel's "phone can't connect" note)
- apps/mobile/src/** only for the pairing failure wording if needed
- docs/specs/desktop-app.md, worker-protocol.md (firewall section), releases.md (install step), docs/decisions/ (new ADR)

## Must not touch
- The listener's binding rules (loopback + private LAN only); never add a Public or Domain rule, never UPnP
- Safety, approval or permission code paths
- Accepted ADRs (supersede only)

## Done when (proof)
- [ ] `server_rule_is_private_profile_local_subnet_only` (the rule definition), `firewall_status_reports_each_rule`
- [ ] The Windows-only netsh/COM test of P1-22 extended to the server rule (runs on Windows CI)
- [ ] `fix_needs_a_press` and a vitest for the This PC line
- [ ] `just check` passes; no new warnings
