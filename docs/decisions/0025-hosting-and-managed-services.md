# Hosting and managed services for v1

## Status
Superseded by ADR-0028 (2026-12-02: local only, no cloud, no accounts). Was: Proposed (2026-12-02). Becomes Accepted when the owner has created the accounts (docs/plan/owner-setup.md).

## Context and Problem Statement
ADR-0008 and the deployment table name candidates but no choice. M0 needs a host for one Rust service with long-lived bridge WebSockets, managed Postgres with row-level security, S3-compatible object storage with presigned URLs, a secrets manager, and an identity provider that supports OAuth 2.1 for MCP connectors and a React Native app.

## Decision Drivers
- D5 solo-operable, cost-proportional; WebSockets that are not cut while idle
- MCP connector auth: Dynamic Client Registration and/or Client ID Metadata Documents
- An Expo/React Native sign-in SDK

## Considered Options
- Host: Fly.io, Render, Railway
- Postgres: Neon, Supabase, the host's own
- Objects: Cloudflare R2, S3
- Identity: WorkOS AuthKit, Stytch, Auth0, Clerk

## Decision Outcome
Proposed: **Fly.io** (no idle timeout on WebSockets; sends a GoAway frame before restarts; small always-on machines), **Neon** Postgres, **Cloudflare R2** (S3 presigned GET/PUT, no egress fees), and **Clerk** for identity (MCP guides, DCR and CIMD, a maintained Expo SDK, a generous free tier). Auth0 is the fallback (MCP auth GA, `react-native-auth0`). Secrets go in Fly secrets for runtime configuration, with the approval-token signing key kept there encrypted. Railway was set aside: there are 2026 reports of long-lived WebSockets being cut. Facts are from vendor pages as summarised on 2026-12-02; they are rechecked at sign-up.

Fit notes:
- Fly's default soft limit of 20 connections per machine must be raised for bridge sockets.
- Neon's free tier scales to zero, which is fine for development but needs a paid plan for production.
- R2 presigned URLs work only on the `<account>.r2.cloudflarestorage.com` endpoint, and browser uploads need a bucket CORS policy.

Code depends only on interfaces, so the choice can change: a Postgres URL, `object_store` (local filesystem in development, S3 API in production), OIDC/JWKS token verification, and environment-provided secrets.

### Consequences
- Good: Development and CI need no vendor accounts: Docker Postgres, the local filesystem and a development token issuer.
- Bad: Proposed until the owner signs up; production deploys wait for it.
