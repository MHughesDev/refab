# The queue routes "best available" when a job is queued, and an approval is bound to one printer

## Status
Accepted (2026-12-03). Follows from ADR-0007 (the job state machine), ADR-0015 (tokens minted at start), ADR-0023 (auto-approve) and ADR-0028 (one install, several printers). Implemented by M2-05.

## Context and Problem Statement
With several printers, a person or an agent wants to say "print this on whichever printer is best" instead of naming one. `configuration.md` listed routing rules but nothing said when a printer is chosen, what "best" means, or how routing relates to approval. A G-code file is made for one printer's profile (its start G-code, nozzle, volume), and a person who approves a print approves it on a printer they can see. Routing must not become a way around approval (rule 1) or around the bridge's checks (rule 3).

## Decision Drivers
- Rule 1: the approval names exactly what will run where.
- Predictable results: the same state gives the same choice, so the person and the agent can understand it.
- G-code is printer-specific; sending one printer's G-code to another must be a deliberate, checked case.
- An approval at bedtime should not be needed again at 3 a.m. because a printer freed up.

## Considered Options
- **Early binding** (chosen): pick the printer when the job is queued (before slicing a model), so the approval names it; move it later only when its printer cannot run it, and then ask again.
- **Late binding:** keep "best" jobs in one fleet queue and pick a printer when one is idle; approve then.
- **Approval per group of printers:** approve "any of these three", bind at start.

## Decision Outcome
Chosen: early binding.
- A job names a printer, or asks for `best`. For a model (an uploaded model or a design version), `best` is chosen before slicing, and the job is sliced for that printer. An uploaded G-code file is never routed: it names its printer, because Refab cannot know which machine it was made for.
- **Best** is a filter, then an order. The filter (every hard constraint): the printer is on this install, in the agent's allow-list, enabled, its bridge connected and the printer reporting a state that is not `offline` or `error`, not held for a person (a fault pause, an identity check), accepting this job (`queue.accept`), the kill switch not engaged, and the job fits it (nozzle and loaded material match, the model fits the build volume, the caps are known). The order, first difference wins: fewest jobs ahead on the printer; can start now (inside its schedule and outside quiet hours with no starts); least recently used; then the printer ID (the oldest printer first). The approval mode is not a criterion: routing neither seeks nor avoids a printer because of how it approves.
- **Approval binds to a printer.** An approval request names its printer and the G-code's SHA-256. A token is minted only when the job's printer and G-code are those of its approval; otherwise the job goes back to `awaiting_approval`. Under auto-approve the same holds for the standing decision: it is taken again for the new printer.
- **Re-routing** happens only to a job that asked for `best`, while it is `awaiting_approval` or `queued`, when its printer can no longer run it (removed, disabled, offline for 5 minutes, in error, held for a person, or no longer accepting it), and only to a printer with the same slicing profile (the SHA-256 of the slicer profile Refab made for it), so the G-code is the one made for that machine. A re-routed job asks for approval again on the new printer. Jobs are never moved once `delivering`.

The exact rules are in `docs/specs/configuration.md` ("Routing rules"), `job-lifecycle.md` ("Routing (M2)") and `jobs-api.md` ("Routing (M2)").

### Consequences
- **Good:** the person approves a print on a printer they can see, once; nothing runs anywhere else without a new approval.
- **Good:** routing is deterministic and testable; the same state gives the same printer.
- **Bad:** a job approved on a busy printer does not jump to another that frees up first. That is deliberate: the approval was for that printer. Spreading work happens when jobs are queued (fewest jobs ahead).
- **Bad:** an uploaded G-code file cannot be routed. A model or a design can.
