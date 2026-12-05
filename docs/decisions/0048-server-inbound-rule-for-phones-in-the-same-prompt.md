# The server's inbound rule for phones, in the same administrator prompt

## Status
Accepted (2026-12-03), G-03, by the orchestrator under the owner's standing approval. Supersedes the inbound-rule clause of ADR-0032 ("added by the installer, which already adds the server's inbound rule") and extends ADR-0042 (one administrator prompt) to that rule. ADR-0032 and ADR-0042 are otherwise unchanged.

## Context and Problem Statement
Phones reach the server on the PC's private local network (ADR-0027, ADR-0028): HTTPS on the local-network listener, a private address on port 47101, behind "a Windows Firewall rule for private networks only". ADR-0032 says the installer already adds that rule. It does not (ADR-0042, "More Information"). Today the phone can reach the PC only after the person answers Windows' own prompt the first time the server listens, and that prompt can offer Public networks too. A person who ticks Public, or who misses the prompt, gets a PC that is open on networks it should not be, or a phone that cannot connect without knowing why.

P1-22 already asks for one administrator prompt at install, for the workers' rules (ADR-0042). The server's rule needs the same rights.

## Decision Drivers
- CLAUDE.md rule 4: the server listens only on loopback and the private local network, never a public interface, never UPnP or a forwarded port.
- As few administrator prompts as possible; never one on an update into the same folder once the rules are in place.
- Printing on the PC never depends on phones or on the prompt.
- A person who declined the prompt can see why the phone cannot connect, and fix it from the tray without reinstalling.

## Considered Options
1. **The server's rule in the same list and the same prompt as the workers' rules** (chosen).
2. Keep relying on Windows' own prompt: no rule of ours, and the prompt may offer Public.
3. A rule on every profile, limited to the local subnet: on a network Windows calls Public (a café, a hotel), anyone on that subnet could reach the listener, against rule 4.
4. A second administrator prompt when the person first turns on phone access: one more prompt and one more elevated path, for a rule that allows nothing while no listener is bound.

## Decision Outcome
Chosen: option 1.

**The rule** (`worker-protocol.md`, "The firewall rules"; `services/api/src/workers/firewall.rs`, `server_rule`):
- name `Refab phone access: refab-api.exe` (fixed, so adding it again replaces it);
- program `<install>\refab-api.exe`, the install folder `refab-api firewall add` runs from (never one it is given);
- inbound, allow, enabled, TCP, local port 47101 only (the local-network listener's port, `listen::DEFAULT_LAN_PORT`, the tray's `lan::LAN_PORT`);
- **profile Private only**, never Public or Domain;
- remote addresses `LocalSubnet` only;
- no edge traversal.

In place means exactly that; a rule of that name that differs in any way (on Public or Domain too, another port, every remote address, edge traversal) is not in place, and `add` replaces it.

**One list, one prompt.** `refab-api firewall add | remove | check | present` act on the workers' rules and the server's rule together. The installer's hooks do not change: `check`, and only when it fails, `add` through the administrator prompt. So a new install asks once for both. An update from a version that had only the workers' rules finds the server's rule missing and asks once more; after that, updates into the same folder ask nothing.

**Removal.** Uninstall removes the server's rule with the workers' rules, through the same prompt, only if any is present, and never during an update.

**Declined.** The install still finishes and everything on the PC works: printing, the window, agents on the PC. The installer's one message says that phones cannot connect and designs and scans stay off until the rules are added. The workers' check before runs reads only the workers' rules, so the server's rule never turns designs off, and the workers' rules never turn phones off.

**Status and Fix, in the tray.** `refab-api firewall status` (no administrator) prints each rule's state: in place, missing, wrong, or not checkable. The tray reads it when it starts, every 10 minutes, and after `Fix`, and shows it in Home › This PC (`desktop-app.md`) and, when the server's rule is not in place, as a note on the phone pairing panel saying why phones cannot connect and how to allow them. `Fix` is the tray's own command (`fix_firewall`), with the press of its own button (W-03): it runs `<install>\refab-api.exe firewall add` through Windows' administrator prompt, the same command the installer runs, then reads the status again. No agent reaches it: no server route, no tool.

### Consequences
- Good: the listener's exposure is set by Refab, not by whatever the person ticked in Windows' prompt; the rule is visible in Windows Firewall under a Refab name; the person sees the firewall's state and can fix it without reinstalling.
- Bad: on a network Windows calls Public, phones cannot connect, and Windows' own prompt may still appear the first time the server listens there. The person sets the network to Private (the pairing panel's note says so) and must not allow Public in that prompt. A PC whose network is a Domain network cannot be reached by phones in v1.
- Bad: the first update after this change asks for the administrator prompt once more.
- Neutral: the rule allows nothing while phone access is off, since nothing listens on the port. On Linux and macOS (development only) nothing is checked.

## More Information
- `services/api/src/workers/firewall.rs` (`server_rule`, `install_rules`, `firewall_status`), `firewall_windows.rs`, `apps/bridge/src-tauri/windows/hooks.nsh`, `apps/bridge/src-tauri/src/firewall.rs` (the status and `Fix`).
- `docs/plan/hardware-test-install.md` still tells the tester to answer Windows' prompt with Private only; with this rule in place the prompt should not appear on a Private network.
