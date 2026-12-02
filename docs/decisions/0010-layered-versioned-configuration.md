# Layered, versioned configuration with field ownership

## Status
Accepted (2026-12-02)

## Context and Problem Statement
Settings exist at account, location, bridge, printer and job levels, with safety-critical fields.

## Decision Drivers
- D1 safety
- D4 modifiability
- Auditability

## Considered Options
- Layered JSON settings per scope + resolver + field ownership
- Ad-hoc columns per table

## Decision Outcome
Chosen option: **Layered JSON settings per scope + resolver + field ownership**, because inheritance, auditing and 'agent cannot change safety fields' are enforced in one place. See docs/specs/configuration.md.

### Consequences
- Good: Consistent behavior; undo via versions
- Bad: Schema must be maintained carefully
