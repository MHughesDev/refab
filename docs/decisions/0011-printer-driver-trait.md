# One printer driver interface in the bridge

## Status
Accepted (2026-12-02)

## Context and Problem Statement
Many printer brands with different protocols must be supported.

## Decision Drivers
- D4 modifiability
- D1 safety

## Considered Options
- One Rust trait per capability set, one module per brand
- Brand logic spread through the bridge

## Decision Outcome
Chosen option: **One Rust trait per capability set, one module per brand**, because a new brand is one module; safety gate and cloud link stay brand-agnostic. See docs/specs/printer-driver-interface.md.

### Consequences
- Good: Isolated brand risk (e.g. Bambu policy changes)
- Bad: The trait must be designed carefully up front
