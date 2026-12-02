# Auto-approve: a standing approval that needs both the cloud setting and a local opt-in on the bridge

## Status
Accepted (2026-12-02). Owner's product decision. Supersedes the bed-clear clause of ADR-0015 ("an auto-approve rule never supplies a bed-clear confirmation"); the rest of ADR-0015 stands. Changes CLAUDE.md rule 3 and the kill-switch behaviour in the safety policy.

## Context and Problem Statement
The owner wants an approval mode, **Auto-approve**, in which physical actions from allowed agents start without a human tap, within user-set limits. Until now, starts needed a tap (`always_ask`) and bed-clear was confirmed per print by a person. CLAUDE.md rule 3 says the bridge enforces bed-clear even if the cloud is wrong. A compromised or buggy cloud must therefore not be able to switch auto-approve on by itself.

## Decision Drivers
- D1: "bypass" means bypassing the human tap only, never a limit
- CLAUDE.md rule 3: the bridge stays an independent check
- CLAUDE.md rule 6: only the user changes it, never an agent
- When the physical state changes unexpectedly, a human looks again

## Considered Options
- Cloud setting only
- Cloud setting **and** a local opt-in ticked in the bridge tray on the PC
- No auto-approve

## Decision Outcome
Chosen option: **cloud setting and a local bridge opt-in**.

1. **Modes per printer:** `always_ask` (default) or `auto_approve`. In auto-approve, the user sets, per printer:
   - which agents may use it (Refab Assistant, Claude, ChatGPT, named clients);
   - allowed materials;
   - max nozzle and bed temperatures (never above the printer's hard caps);
   - max print duration;
   - allowed hours.

   An agent is auto-approved on a printer only if the printer is in auto-approve **and** the agent is on its list. Anything outside a limit falls back to asking.
2. **Only the user** changes the mode or its limits, in the app's settings card or on refab.ai. Every agent tool that tries gets a refusal with a link the user can open. The fields are user-owned (ADR-0010).
3. **Standing bed-clear acknowledgment.** Turning auto-approve on requires the user to accept: "I'm responsible for keeping this printer's bed clear." It is recorded with user, printer and time. Under auto-approve it replaces the per-print bed-clear confirmation.
4. **Local opt-in.** Auto-approve works only on a printer where the user has also ticked "Allow auto-approve" in the bridge tray on that PC. That flag is set only locally, stored on the bridge, reported to the cloud read-only, and never written by `config.sync`.
5. **Tokens.** Under auto-approve the cloud mints the approval token from the standing policy. The token says `approval: standing` and names the acknowledgment and the limits that applied. The bridge accepts a standing token only if its local opt-in is ticked for that printer, and then still runs every normal rule: expiry and run-once, clock, synced settings, allowed set, token binding, printer idle, temperature caps, G-code scan. It also checks the file's temperatures against the token's stated limits.
6. **Auto-approve covers starting queued jobs only.** Resuming after a fault always needs a human tap, even under auto-approve, because the physical state changed. Faults include filament runout, a thermal warning, failed-print detection, a printer error, or a USB print interrupted by a bridge restart or sleep. The bridge knows why it paused, and accepts a resume after a fault only with a human-kind token.
7. **Kill switch.** It does four things:
   - cancels every running job on the account;
   - holds the queue;
   - turns auto-approve OFF on every printer;
   - suspends every agent grant except `view`, including the Assistant's.

   Agents still see the state on their next call, but nothing restarts until the user turns things back on. Turning auto-approve back on needs the acknowledgment again.
8. **Never bypassed:** the bridge's local limits, command expiry and run-once, firmware protections, and the kill switch.

CLAUDE.md rule 3 is reworded to name the standing acknowledgment, the local opt-in and the fault-resume rule.

### Consequences
- Good: Overnight and batch printing without taps, for users who choose it, while a cloud compromise alone cannot start a print on a printer whose owner did not opt in at the PC.
- Good: Faults always bring a human back.
- Bad: Two places to switch on. That is intended. The app explains it, and the printer card shows "cloud: on · PC: off" plainly.
- Bad: An unattended queue stops at the first fault. That is intended.
