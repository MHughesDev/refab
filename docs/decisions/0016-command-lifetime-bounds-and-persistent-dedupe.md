# Command lifetime is bounded, dedupe is persistent, and clock skew blocks physical commands

## Status
Accepted (2026-12-02). Refines ADR-0003; does not replace it.

## Context and Problem Statement
ADR-0003 makes commands expire and run at most once. The protocol keeps recent command IDs for 24 h, but the expiry window is "configurable" with no upper bound. A command that lived longer than the dedupe window could run twice. The dedupe list was not said to survive a bridge restart. And expiry is checked against the bridge's clock, which may be wrong.

## Decision Drivers
- D1 physical safety: no command runs twice or late
- D2 outage tolerance: restarts and reconnects must not reopen a replay window

## Considered Options
- Bound the lifetime, persist the dedupe store, refuse physical commands under clock skew
- Keep IDs forever
- Have the bridge ask the cloud before executing each command

## Decision Outcome
Chosen option: **bounded lifetime + persistent dedupe + skew guard**, because each piece is small, local and testable, and together they close the replay window without a network round-trip.

- **Lifetime:** `expires_at − ts` must be at most **10 minutes** (default 60 s). The bridge rejects a longer-lived command with `ack {status: "rejected", reason: "lifetime_too_long"}`. The configurable expiry (configuration spec) is clamped to this bound.
- **Dedupe:** the bridge stores executed and rejected command IDs on disk for 24 h, which is far longer than any command can live. The store is loaded before the bridge connects. A corrupt or missing store is treated as "unknown": the bridge rejects every command whose `ts` is earlier than its own start time.
- **Clock:** every `pong` from the hub carries `server_time`. The bridge keeps the measured offset. While the offset is unknown or larger than **30 s**, the bridge refuses commands that heat, move or start (`reason: "clock_skew"`) and reports it. Stop-direction commands (pause, cancel, emergency stop) are never refused for skew.

### Consequences
- Good: No command can be both still valid and forgotten. Restarts don't open a gap.
- Good: A wrong PC clock fails safe (no starts) and is visible to the user.
- Bad: A long outage with a wrong clock blocks starts until the clock is fixed or the hub is reachable.
