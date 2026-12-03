# Auto-approve in M2: how a standing token is minted and checked, how long the acknowledgment lasts, and what ends it

## Status
Accepted (2026-12-03). Extends ADR-0023 (which stands unchanged) with the rules M2 builds; follows ADR-0015 (tokens minted at start), ADR-0016 (command lifetime) and ADR-0037 (set-up values an agent wrote). Implemented by M2-06.

## Context and Problem Statement
ADR-0023 decided that a printer may start queued jobs without a tap when a person set `auto_approve` with a standing bed-clear acknowledgment and also ticked "Allow auto-approve" in the tray on the PC. It left open how long the acknowledgment lasts, what ends it, how a standing token is minted, which limits exist, and what the bridge checks on its own, so that a wrong server cannot start a print (rule 3).

## Decision Drivers
- Rule 3: the bridge enforces its limits even if the server is wrong.
- Rule 6 and ADR-0023: only a person turns it on, and someone has to be at the PC once.
- A finished print leaves a part on the bed, and a failed, cancelled or stopped one leaves something worse: after anything but a clean finish a person must look again.
- The bridge has no time zone data; its checks must not need it.

## Considered Options
- **Acknowledgment lifetime:** until revoked; a fixed 7 days (chosen, renewed by one tap); 24 hours.
- **What ends it:** only the person and the kill switch; also any interruption of a print on that printer (chosen).
- **Bridge checks:** the tick and the server's mode only (ADR-0023 as written); also the acknowledgment's time against the bridge's own record of interruptions, its age, the agent, the token's lifetime and a count of standing starts (chosen).
- **Daily limit:** per calendar day in the install's time zone; per rolling 24 hours (chosen).

## Decision Outcome
1. **When no person is needed.** A start needs no tap only when every one holds: the printer's `approval_mode` is `auto_approve`; its standing acknowledgment is present and less than 7 days old; the tray's "Allow auto-approve" tick is on for it; the job was queued by an agent on `auto_approve.allowed_agents` (a person's own job needs no approval in any mode); the job's material, nozzle and bed temperatures and estimated time are within the limits; the local time is inside `allowed_hours`; fewer than `auto_approve.max_jobs_per_day` standing starts on the printer in the last 24 hours; no policy-relied set-up value is an agent's unconfirmed one (ADR-0037); and every other check of the policy passes. Anything else asks a person, and the agent is told which rule failed.
2. **The acknowledgment** says: "I'm responsible for keeping the bed of <printer> clear. Refab may start prints on it without asking me, within these limits." It records the person, the printer and the time, lasts 7 days, and is renewed by the same tap. It is **ended**, and `approval_mode` returns to `always_ask` on that printer (a settings version by `system`, and the person is told), by: a fault pause or a printer error during a job; a job that failed or was cancelled after it started, by anyone; Stop Printer; the kill switch (every printer); a change of the printer's connection or an identity check; its 7 days running out; the printer's removal; and the person turning it off. Turning it on again needs a fresh acknowledgment. An agent's unconfirmed nozzle or material, a limit that does not hold, or the daily count only make that one start ask a person.
3. **The standing token** is minted by the server only when the job is next on an idle printer and its file is in the bridge's cache, for that one job on that one printer, with a lifetime of at most 120 seconds, after the whole policy is checked again at that moment. If the check fails then, the job asks a person (`awaiting_approval`) instead.
4. **The bridge checks again, locally,** before it accepts a standing token: the tick is on; the last `config.sync` says `auto_approve` with an acknowledgment whose person and time are the token's; the acknowledgment is less than 7 days old by the bridge's clock; it is newer than the last interruption the bridge itself saw on that printer (a fault pause, an error during a job, a job failure, an emergency stop, a cancel of a running print, a lost connection during a print, a connection change); the token's agent is on the synced list; the token lives at most 120 seconds; fewer than the synced daily limit of standing starts were accepted on the printer in the last 24 hours (counted by the bridge, kept on disk with its dedupe store); then, as for every start, idle, caps and the G-code scan against the lower of the token's and the synced limits. The bridge reports the time of its last interruption with its local settings, so the server ends the acknowledgment even when it missed the event.
5. **Resume after a fault** always needs a person, in every mode (ADR-0023); unchanged.

What stays server-only, and why: allowed hours (time zones live in the server), the estimated time (the slicer's estimate), the material (the slicer's comment) and the unconfirmed set-up values. A wrong server could pass those; it still cannot start a print without the tick a person set at the PC, a fresh acknowledgment, an idle printer, the caps and the scan.

The exact rules are in `docs/specs/safety-policy.md` ("Approval modes", "Bridge local gate") and `jobs-api.md` ("Auto-approve (M2)").

### Consequences
- **Good:** after anything but a clean finish, a person has to look at the printer before it starts again on its own; the bridge enforces that even if the server forgets.
- **Good:** a token minted with old or looser terms is refused at the bridge.
- **Bad:** the person renews the acknowledgment weekly, and after any failed or stopped print turns auto-approve on again. That is intended.
- **Bad:** the daily limit is per 24 hours, not per calendar day, so its count does not reset at midnight.
