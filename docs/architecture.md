# Architecture

Designed with the Attribute-Driven Design method. Decisions are recorded in `docs/decisions/`.

## 1. Architectural drivers

| # | Driver | Scenario the system must pass |
|---|---|---|
| D1 | **Physical safety** | An agent, a bug or a compromised account tries to start a print or heat a printer. Nothing happens unless the user's approval policy allows it, and the bridge still enforces local limits even if the cloud is wrong. |
| D2 | **Prints survive outages** | Internet or cloud goes down mid-print: the print continues, and no stale command (e.g. start) executes after reconnecting. |
| D3 | **Security** | Printers are never reachable from the internet; bridges connect outbound only. A stolen agent token is limited to its scopes and revocable instantly. |
| D4 | **Modifiability** | A new printer brand is one new driver module in the bridge. A new AI client needs no change (MCP standard). |
| D5 | **Solo-operable and cost-proportional** | Managed services, no Kubernetes. GPU and LLM costs are incurred only per job or per Assistant conversation, and are metered against credits. |
| D6 | **One rule set for every agent** | The in-app Assistant and outside MCP agents use one tool layer with identical powers; human-only controls never pass through any agent (ADR-0021, ADR-0022). |
| D7 | **Runs without our cloud** | The user switches a PC to local server mode: prints, approvals and the Assistant work with no Refab cloud, through the same code and the same three safety layers, and nothing on the PC is reachable from the internet (ADR-0027). |

**Constraints:** one developer; v1 is Android + Windows; commercial product (avoid modifying AGPL code); Bambu can change third-party access rules; ChatGPT custom MCP availability is limited to some plans.

## 2. Style
**Modular monolith + async workers + edge bridge.** Chosen over microservices (too much operational load for one developer) and all-serverless (poor fit for long-lived bridge connections). Modules have clean boundaries so any can be split out later.

## 3. Components

**Languages (ADR-0014):** Rust core (API, MCP, Device Hub, bridge, protocol), Python workers where geometry libraries require it, TypeScript + React for UIs.

```
 Android app (Assistant chat + A2UI cards)   Claude / ChatGPT / any MCP agent
     │ HTTPS / WS (human actions; chat + A2UI)   │ MCP (Streamable HTTP) + OAuth 2.1
     ▼                                            ▼
┌────────────────────── services/api (Rust) ────────────────────────┐
│ HTTP + WS API (human actions) │ Refab Assistant │ MCP server      │
│        both agents are thin adapters over ONE tool layer          │
│ Modules: accounts · fleet · config resolver · jobs/queue/routing  │
│          approvals & policy · files · notifications · credits     │
│          activity log · Device Hub (bridge connections)           │
└──────┬─────────────────────────┬──────────────────────────┬───────┘
       │ job queue (Postgres)     │ commands / telemetry      │
       ▼                          ▼                           ▼
 services/workers (Python)   Bridges (outbound WS)        Storage
 • photogrammetry (KIRI API;     ▲                        • Postgres (system of record,
   later own GPU COLMAP/OpenMVS) │                          row-level tenant isolation)
 • mesh cleanup                  │                        • Object storage (photos, meshes,
 • CAD agent (LLM + build123d    │                          CAD, G-code) via presigned URLs
   in a sandbox)                 │                        • Redis (presence, pub/sub)
 • slicing (OrcaSlicer CLI)      │
 • preview renders               │
                     ┌───────────┴──── apps/bridge (Rust + Tauri) ─────────────┐
                     │ Cloud link: reconnect, acks, expiry, idempotency         │
                     │ Local safety gate │ Job cache │ Secret store (DPAPI)      │
                     │ Drivers (one trait): USB Marlin · Moonraker · OctoPrint  │
                     │                      PrusaLink · Bambu (dev mode) · …    │
                     │ Discovery (mDNS/SSDP) │ Webcam relay │ Updater │ Tray UI  │
                     └──────────────────────────────────────────────────────────┘
```

### Responsibilities
| Component | Owns | Depends on |
|---|---|---|
| Accounts | Users, sessions, OAuth clients and agent grants | Managed identity provider |
| Fleet | Bridges, printers, capabilities, presence | Device Hub |
| Config resolver | Layered settings, field ownership, versioning | Postgres |
| Jobs / queue / routing | Job lifecycle state machine, queue, printer selection | Fleet, config, workers |
| Approvals & policy | Agent scopes, approval rules, approval requests | Config, notifications |
| Device Hub | Bridge WebSocket sessions, command delivery, telemetry fan-out | Redis (when > 1 instance) |
| Files | Upload/download URLs, retention | Object storage |
| Tool layer | Every agent tool, defined once: schema, scope, the one service call it makes | All services |
| Refab Assistant | The in-app agent: conversation, model calls (Claude API), A2UI cards; acts under its own agent grant | Tool layer, LLM API |
| MCP server | Exposes the tool layer over Streamable HTTP + OAuth 2.1 | Tool layer |
| Workers | Heavy compute steps of the pipeline | Object storage, external APIs |
| Bridge | Driving printers locally and safely | Device Hub |

## 4. Key flows

### Agent starts a print
The agent is the in-app Assistant or an outside MCP agent; the path is identical.
1. Agent calls `request_print`. API checks the agent grant's scopes, the printer allow-list and the approval policy.
2. If the printer is in `always_ask`, or an auto-approve limit fails, the job moves to `awaiting_approval`; the app shows an approval card (human-only) and pushes. Under `auto_approve` for this agent within limits, it is queued with no tap (ADR-0023).
3. When the printer is free the job is delivered (`job.prepare`). Under `always_ask`, if the printer requires it, the user confirms "bed is clear". Under `auto_approve` the standing acknowledgment applies. The cloud mints a signed approval token (ADR-0015, ADR-0023), and Device Hub sends `job.start` with `id`, `expires_at` (default 60 s) and the token.
4. Bridge local gate re-checks: command not expired or duplicated, token valid for this job and printer, bed-clear present (or, for a standing token, the printer's local auto-approve opt-in ticked), printer idle, temperatures within caps, G-code scan passed. Then it starts and acks. A retryable rejection (e.g. not idle) sends the job back to the queue for a fresh command later.
5. Telemetry streams back to the app and the agent.

### Outage mid-print
- USB print: the bridge keeps streaming from its local job cache (`on_cloud_disconnect: continue`, the default). Wi-Fi printers already hold the file.
- The bridge buffers telemetry. On reconnect it sends a full state snapshot; the cloud reconciles. Commands that expired while offline are rejected, never replayed.

### Photos → part
A **design** goes `created → capturing → reconstructing → cleaning → intake → modeling → review → approved`; a **print job** then goes `draft → slicing → ready → awaiting_approval → queued → delivering → awaiting_bed_clear (if required) → starting → printing → completed | failed | cancelled | not_delivered`. The state machines are defined in `docs/specs/job-lifecycle.md`, which is authoritative.

## 5. Deployment (v1)
| Component | Where |
|---|---|
| services/api (incl. MCP and Device Hub) | Managed container host (e.g. Fly.io or Render), 1–2 instances |
| Postgres | Managed (e.g. Neon, Supabase or the host's offering) |
| Object storage | Cloudflare R2 or S3 |
| Redis | Managed (needed once there is more than one API instance) |
| Workers | Containers pulling from the queue; GPU/LLM-heavy steps on demand (e.g. Modal or RunPod later) |
| Identity | Managed provider with OAuth 2.1 support for MCP connectors |
| Bridge | User's Windows PC, signed installer, auto-update |
| Mobile app | Google Play |

### Local server mode (ADR-0027)
The same server can run on the user's Windows PC instead of our cloud. The bridge's server mode (`cloud` by default, or `local`) is set only by a person in the tray.

| Component | Where, in local mode |
|---|---|
| services/api (incl. MCP, Device Hub, policy, Assistant adapter) | The user's PC, shipped in the bridge installer and supervised by the bridge; listens on the LAN only, HTTPS with a certificate the phone pins |
| Postgres | Bundled PostgreSQL 16 on `127.0.0.1`, same migrations and RLS |
| Object storage | Local filesystem (`object_store`) |
| Identity | The local server issues its own tokens; phones join by scanning a QR code in the tray |
| Secrets | Windows DPAPI |
| Slicing | The slicer the user installed (OrcaSlicer or PrusaSlicer), called unmodified through its command line; never bundled |
| Workers (Photos → CAD) | Cloud only in v1 |
| Notifications | In the open app and Windows notifications; no push |

## 6. Risks and tradeoffs
| Type | Item | Mitigation |
|---|---|---|
| Risk | Bambu changes third-party access again | Isolated driver, labeled beta |
| Risk | Windows sleep / USB power saving breaks USB streaming | Block sleep during prints, detect and warn about USB selective suspend, connection watchdog |
| Risk | AI CAD quality and LLM cost | Mandatory user review, credit caps, track fit success |
| Risk | Assistant conversation cost: every chat turn is model usage on our bill | Meter per account against credits, monthly caps, server-side summarisation, price tiers that cover it (ADR-0021) |
| Risk | Auto-approve starts a print on an uncleared bed | Standing user acknowledgment + local bridge opt-in + all bridge limits; faults always need a human (ADR-0023) |
| Risk | A2UI is young; no React Native renderer | Pin spec v1.0, our own renderer tested with the A2UI conformance suite (ADR-0022) |
| Risk | Prompt injection makes an agent request a print | Approval policy + bridge gate: an agent alone cannot start a print unless the user pre-authorized it within limits |
| Risk | AGPL tools in a commercial cloud | Run unmodified as separate processes; legal review before launch |
| Sensitivity | Command expiry window | Default 60 s, configurable |
| Tradeoff | Cloud slicing (consistent profiles) vs bridge slicing (offline, no big downloads) | Cloud for v1, revisit |
| Tradeoff | Phone-signed approvals (stronger) vs complexity | Defer to v2 |
