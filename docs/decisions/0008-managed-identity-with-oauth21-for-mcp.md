# Managed identity provider with OAuth 2.1 for MCP

## Status
Superseded by ADR-0028 (2026-12-02: local only, no cloud, no accounts). Was: Accepted (2026-12-02)

## Context and Problem Statement
The app needs accounts, and MCP connectors in Claude/ChatGPT need OAuth.

## Decision Drivers
- D3 security
- D5 simplicity

## Considered Options
- Managed provider supporting OAuth 2.1 / dynamic client registration
- Self-built OAuth server

## Decision Outcome
Chosen option: **Managed provider supporting OAuth 2.1 / dynamic client registration**, because auth is high-risk to build alone. Candidates: WorkOS, Stytch, Auth0, Clerk; choose by MCP connector support and price.

### Consequences
- Good: Faster, safer auth; standard connector flows
- Bad: Vendor dependency and per-user cost
