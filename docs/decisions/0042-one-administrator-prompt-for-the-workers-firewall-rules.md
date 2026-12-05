# One administrator prompt at install, for the workers' firewall rules

## Status
Accepted (2026-12-03). The owner gave the orchestrator authority for decisions like this one. It adds an exception to the per-user install with no administrator prompt (`releases.md`), only for the rules that keep the workers off the network (`worker-protocol.md`, "No network"). ADR-0031 and ADR-0032 are otherwise unchanged.

## Context and Problem Statement
The Photos → CAD workers run code from libraries Refab does not write (build123d, Open CASCADE, AliceVision), on files people give them. `worker-protocol.md` requires that they cannot use the network: Windows Firewall rules that block all outbound traffic for the workers' `python.exe` and every program in the engine pack. A Python audit hook inside the worker is a second guard, not the first.

The installer is per user (`installMode: currentUser`). It has no administrator rights, and `releases.md` promised that it never asks for them. Adding a Windows Firewall rule needs administrator rights. So either the rules never get added, or the installer asks once.

## Decision Drivers
- Safety: a worker that runs untrusted geometry must have no network, enforced by the operating system (CLAUDE.md rule 4, `worker-protocol.md`).
- As few administrator prompts as possible. Never ask on an update into the same folder.
- Printing must never depend on Photos → CAD.

## Considered Options
1. **One administrator prompt, only when rules are missing** (chosen).
2. A per-machine install that runs elevated every time: a prompt on every update, and a larger change to the release design.
3. No firewall rules, relying on the audit hook alone: a library's own native code is not stopped by a Python hook.
4. A Windows service that adds the rules: a privileged component we do not otherwise need.

## Decision Outcome
Chosen: option 1, as built in P1-22 (`worker-protocol.md`, "The firewall rules"; `releases.md`, "For the user").
- The installer runs `refab-api firewall check`, which needs no administrator rights. Only when rules are missing does it run `refab-api firewall add` through Windows' administrator prompt. `firewall add` works only on the install folder it runs from; it takes no paths.
- The rules cover the engine pack's programs in advance, so adding the pack later from the tray needs no administrator rights.
- If the person declines the prompt, the install still finishes. Printing works, and the server refuses to run any design or scan until the rules are in place, saying how to fix it.
- Uninstall removes the rules, through the same prompt, only if any are present, and never during an update.

### Consequences
- Good: the workers' network block is enforced by Windows, checked before every run, and visible in Windows Firewall under Refab-specific names.
- Bad: one administrator prompt at the first install, and again only if the rules are lost. The person must be able to approve it.
- Neutral: on Linux and macOS (development only) there is no check.

## More Information
- `apps/bridge/src-tauri/windows/hooks.nsh`, `services/api/src/workers/firewall.rs`.
- ADR-0032 says the installer "already adds the server's inbound rule". It does not; the server's listener relies on Windows' own prompt (`docs/plan/hardware-test-install.md`). A later record may move that rule here too.
