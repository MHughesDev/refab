# Modular monolith with async workers and an edge bridge

## Status
Accepted (2026-12-02)

## Context and Problem Statement
We need a system shape a solo developer can build and operate, that keeps prints safe and survives outages.

## Decision Drivers
- D5 solo-operable
- D1 safety
- D2 outage tolerance
- D4 modifiability

## Considered Options
- Microservices
- All-serverless
- Modular monolith + async workers + edge bridge

## Decision Outcome
Chosen option: **Modular monolith + async workers + edge bridge**, because it scored highest against all five drivers: one deployable to operate, heavy compute isolated in workers, and printer control kept local in the bridge.

### Consequences
- Good: Simple deployment and debugging; modules can be split later
- Good: Workers scale to zero for GPU/LLM cost
- Bad: Module boundaries must be enforced by convention and code review
