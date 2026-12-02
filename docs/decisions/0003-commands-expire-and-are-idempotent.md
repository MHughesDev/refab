# Commands carry an ID and expiry and execute at most once

## Status
Accepted (2026-12-02)

## Context and Problem Statement
A command delayed by a network outage (e.g. start print) could execute when nobody expects it.

## Decision Drivers
- D1 safety
- D2 outage tolerance

## Considered Options
- Fire-and-forget
- Queued commands replayed on reconnect
- ID + expiry + at-most-once execution

## Decision Outcome
Chosen option: **ID + expiry + at-most-once execution**, because stale physical actions are the most dangerous failure mode; expiring them is simple and verifiable.

### Consequences
- Good: No surprise prints after reconnect
- Bad: Occasional false failures if the window is too short (default 60 s, configurable)
