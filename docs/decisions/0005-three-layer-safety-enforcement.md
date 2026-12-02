# Safety is enforced in three layers

## Status
Accepted (2026-12-02)

## Context and Problem Statement
Agents, bugs or compromised accounts could try to start prints or heat printers.

## Decision Drivers
- D1 safety
- D3 security

## Considered Options
- Cloud-only checks
- Cloud policy + bridge local gate + printer firmware protection
- Plus phone-signed approvals

## Decision Outcome
Chosen option: **Cloud policy + bridge local gate + printer firmware protection**, because defense in depth removes the cloud as a single point of failure. Phone-signed approvals are deferred to v2.

### Consequences
- Good: An agent alone cannot cause a physical action outside user rules
- Bad: Rules exist in two places and must stay consistent (shared schema in packages/config-schema)
