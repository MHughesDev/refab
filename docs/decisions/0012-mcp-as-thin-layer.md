# MCP server is a thin layer inside the main backend

## Status
Accepted (2026-12-02)

## Context and Problem Statement
Agents and the app must follow identical rules.

## Decision Drivers
- D1 safety
- D4 modifiability

## Considered Options
- MCP handlers call the same application services as the API
- Separate MCP service with its own logic

## Decision Outcome
Chosen option: **MCP handlers call the same application services as the API**, because no duplicated rules; every tool goes through permissions and approval policy.

### Consequences
- Good: One rule set for all clients
- Bad: MCP deploys with the API
