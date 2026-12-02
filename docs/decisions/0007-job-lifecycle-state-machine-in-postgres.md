# Job lifecycle as an explicit state machine in Postgres

## Status
Accepted (2026-12-02)

## Context and Problem Statement
The photo → print pipeline has many long-running, failure-prone steps.

## Decision Drivers
- D2 reliability
- D5 simplicity
- Observability

## Considered Options
- Explicit state machine + Postgres-backed queue
- Workflow engine (Temporal, Inngest)
- Ad-hoc background tasks

## Decision Outcome
Chosen option: **Explicit state machine + Postgres-backed queue**, because clear, retryable states with no extra infrastructure. Move to a workflow engine if the pipeline grows.

### Consequences
- Good: Every job has a visible status and history
- Bad: We write retry/timeout handling ourselves
