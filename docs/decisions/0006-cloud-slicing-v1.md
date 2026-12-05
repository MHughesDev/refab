# Slice in the cloud for v1

## Status
Superseded by ADR-0028 (2026-12-02: local only, no cloud, no accounts). Was: Accepted (2026-12-02)

## Context and Problem Statement
G-code must be generated per printer profile.

## Decision Drivers
- D5 simplicity
- Consistent profiles

## Considered Options
- Cloud slicing (OrcaSlicer CLI in a container)
- Slicing inside the bridge

## Decision Outcome
Chosen option: **Cloud slicing (OrcaSlicer CLI in a container)**, because profiles stay central and consistent and the bridge installer stays small. OrcaSlicer is AGPL, so it runs unmodified as a separate process (see ADR-0013).

### Consequences
- Good: One place to manage profiles
- Bad: No offline slicing; G-code downloads use bandwidth
