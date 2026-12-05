# Use rmcp, the official Rust MCP SDK, for the MCP adapter

## Status
Accepted (2026-12-02). The OAuth part (the protected-resource document and JWKS validation) is superseded by ADR-0040: with no accounts (ADR-0028), the MCP server checks the tray's local grant tokens. The choice of rmcp stands.

## Context and Problem Statement
ADR-0014 noted the Rust MCP SDK might lack Streamable HTTP or OAuth support. The MCP server is a thin adapter over the tool layer (ADR-0012, ADR-0021) and must serve Streamable HTTP with OAuth 2.1 resource-server behaviour.

## Decision Drivers
- Rust core (ADR-0014); permissive licence (ADR-0013)
- Streamable HTTP server; OAuth 2.1 protected-resource behaviour

## Considered Options
- rmcp (modelcontextprotocol/rust-sdk)
- A TypeScript MCP SDK sidecar calling our API
- Hand-written JSON-RPC over axum

## Decision Outcome
Chosen option: **rmcp**. Verified 2026-12-02:
- Licence and version: Apache-2.0, version 3.12.0, released 2026-11-26, actively maintained.
- Transport: the `transport-streamable-http-server` feature provides a Tower service mounted on axum.
- OAuth: its `auth` features are client-side. The resource-server pieces are ours:
  - `/.well-known/oauth-protected-resource`;
  - bearer-token validation against the identity provider's JWKS (`jsonwebtoken`, MIT);
  - the `WWW-Authenticate` challenge.

  That is about 100–200 lines, modelled on rmcp's own example, not copied from any AGPL project.

### Consequences
- Good: One language and one process. Tool schemas come from the tool layer's schemars types.
- Bad: The protected-resource layer is our code and needs its own tests (missing token, wrong audience, expired, revoked grant).
