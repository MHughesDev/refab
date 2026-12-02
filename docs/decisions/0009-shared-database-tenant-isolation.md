# Shared database with per-account isolation

## Status
Superseded by ADR-0028 (2026-12-02: local only, no cloud, no accounts). Was: Accepted (2026-12-02)

## Context and Problem Statement
Customer data must be separated.

## Decision Drivers
- D3 security
- D5 simplicity

## Considered Options
- Shared schema + account_id + row-level security
- Database per customer

## Decision Outcome
Chosen option: **Shared schema + account_id + row-level security**, because simple to operate and secure when enforced in the database.

### Consequences
- Good: One database to run
- Bad: Every query must carry account context
