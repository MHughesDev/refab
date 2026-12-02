# Bridge is the source of truth for printer state

## Status
Accepted (2026-12-02)

## Context and Problem Statement
Cloud and bridge can disagree about printer state after disconnects.

## Decision Drivers
- D2 outage tolerance
- D1 safety

## Considered Options
- Cloud is source of truth
- Bridge is source of truth, cloud keeps a shadow copy

## Decision Outcome
Chosen option: **Bridge is source of truth, cloud keeps a shadow copy**, because only the bridge can observe the printer directly; on reconnect it sends a full snapshot and the cloud reconciles.

### Consequences
- Good: Correct state after outages
- Bad: Cloud views may be briefly stale; UI shows last-seen time
