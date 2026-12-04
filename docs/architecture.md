# Architecture

Designed with the Attribute-Driven Design method. Decisions are recorded in `docs/decisions/`.

Refab is local only (ADR-0028): one install on the user's Windows control PC, no Refab cloud, no accounts. The phone works on the same local network as the PC.

## 1. Architectural drivers

| # | Driver | Scenario the system must pass |
|---|---|---|
| D1 | **Physical safety** | An agent, a bug or someone on the Wi-Fi tries to start a print or heat a printer. Nothing happens unless the user's approval policy allows it, and the bridge still enforces local limits even if the server is wrong. |
| D2 | **Prints survive outages** | The server process stops, crashes, restarts or is updated mid-print, or the PC loses its internet: the print continues, and no stale command (e.g. start) executes after reconnecting. |
| D3 | **Security** | Printers and the PC are never reachable from the internet. The bridge connects only to the server on 127.0.0.1. The server listens only on 127.0.0.1 and the private local network. An unpaired phone gets nothing. A stolen agent token is limited to its scopes and can be revoked in the tray at once. |
| D4 | **Modifiability** | A new printer brand is one new driver module in the bridge. A new AI client on the PC needs no change (MCP standard). |
| D5 | **Nothing to run** | Install and use: no sign-up, no Refab servers, no hosting costs. Model usage runs on the user's own API key. |
| D6 | **One rule set for every agent** | The in-app Assistant and outside MCP agents use one tool layer with identical powers; human-only controls never pass through any agent (ADR-0021, ADR-0022). |
| D7 | **Local only** | Prints, approvals and the Assistant work from one install on the PC, through the same three safety layers. The user's data stays on the PC, apart from the conversation sent to the model API (ADR-0028). |

**Constraints:** one developer; v1 is Android + Windows; open source under MIT (ADR-0030); everything we ship is distributed, so nothing GPL, LGPL or AGPL ships, apart from Open CASCADE as replaceable libraries under ADR-0032 (`docs/licensing.md`); Bambu can change third-party access rules; remote MCP connectors (claude.ai, ChatGPT) need a public URL, so they are out of scope.

## 2. Style
**Modular monolith server + bridge, both on the user's PC, in two processes.** The server is a modular monolith. Microservices would be too much for one developer. The bridge is a separate process so that layer 1 (the server's policy) and layer 2 (the bridge's gate) never share a process: one bug or crash cannot affect both (ADR-0028). Modules have clean boundaries so any can be split out later.

## 3. Components

**Languages (ADR-0014):** Rust for the core (the server: API, MCP server, Device Hub; the bridge; protocol types), TypeScript + React for UIs, and Python for the Photos → CAD workers, which run on the PC (ADR-0031).

```
 Android app, paired by QR                      Agents on the PC
 (Assistant chat + A2UI cards)                  (Claude Desktop, Claude Code, …)
     │ HTTPS on the private local network,          │ MCP over stdio, or HTTP on
     │ pinned certificate, device credential        │ 127.0.0.1, grant token
     ▼                                              ▼
┌──────────── refab-api server (Rust): a child process of the tray app ──────────┐
│ HTTP + WS API (human actions) │ Refab Assistant │ MCP server                    │
│        both agents are thin adapters over ONE tool layer                       │
│ Modules: pairing & grants · fleet · config resolver · jobs/queue/routing       │
│          approvals & policy · files · slicing · notifications · activity log   │
│          Device Hub (the bridge connection)                                    │
└──────┬───────────────────────┬───────────────────────┬───────────────┬─────────┘
       │ command line,          │ WS on 127.0.0.1        │ HTTPS out      │
       │ separate process       │ (bridge connects out)  │                │
       ▼                        │                        ▼                ▼
 The slicer the user            │                 Model API         Storage on the PC
 installed (OrcaSlicer          │                 (user's own key)  • SQLite database
 or PrusaSlicer)                │                                   • files folder (models,
                                │                                     G-code, photos)
                                │                                   • secrets with DPAPI
          ┌─────────────────────┴──── tray app (Tauri) hosting the bridge core ─────┐
          │ Window: the full app; tray-only: pairing, grants, auto-approve tick     │
          │ Server supervision: start, restart, health check, logs                  │
          │ Link: reconnect, acks, expiry, idempotency                              │
          │ Local safety gate │ Job cache │ Secret store (DPAPI)                    │
          │ Drivers (one trait): USB Marlin · Moonraker · OctoPrint                 │
          │                      PrusaLink · Bambu (dev mode) · …                   │
          │ Discovery (mDNS/SSDP) │ Webcam relay │ Updater                          │
          └─────────────────────────────────────────────────────────────────────────┘
```

### Responsibilities
| Component | Owns | Depends on |
|---|---|---|
| Pairing & grants | Paired phones, the tray's credential, agent grants and the hashes of their tokens | Secret store (DPAPI) |
| Fleet | The bridge, printers, capabilities, presence | Device Hub |
| Config resolver | Layered settings (install → location → bridge → printer → job), field ownership, versioning | SQLite |
| Jobs / queue / routing | Job lifecycle state machine, queue, printer selection | Fleet, config, slicing |
| Approvals & policy | Agent scopes, approval rules, approval requests, approval tokens | Config, notifications |
| Device Hub | The bridge's WebSocket session on 127.0.0.1, command delivery, telemetry fan-out | — |
| Files | One-time upload and download URLs, retention, the files folder | Files folder on the PC |
| Slicing | Runs the slicer the user installed, unmodified, through its command line | The user's slicer |
| Notifications | Events to the open app and Windows notifications on the PC | — |
| Tool layer | Every agent tool, defined once: schema, scope, the one service call it makes | All services |
| Refab Assistant | The agent the user talks to in the app: conversation, model calls to the provider the person chose (Anthropic, any OpenAI-compatible endpoint, cloud or local, or none; ADR-0038), A2UI cards; acts under its own agent grant | Tool layer, model API |
| MCP server | Exposes the tool layer to agents on the PC over stdio and Streamable HTTP on 127.0.0.1, with grant tokens | Tool layer |
| Windows app (tray + window) | Hosts the bridge core, supervises the server, and keeps both running in the background. Its window is the full control centre (ADR-0035, `specs/desktop-app.md`): every printer, job, project, approval, phone, grant, setting and log, plus the tray-only controls (pairing, agent grants, the "Allow auto-approve" tick) and the kill switch and Stop. It reaches the server only through its own Rust commands with the tray credential | Bridge, server |
| Bridge | Driving printers locally and safely | Device Hub |

## 4. Key flows

### Agent starts a print
The agent is the in-app Assistant or an outside MCP agent on the PC; the path is identical.
1. Agent calls `request_print`. The server checks the agent grant's scopes, the printer allow-list and the approval policy.
2. If the printer is in `always_ask`, or an auto-approve limit fails, the job moves to `awaiting_approval`. The app shows an approval card (human-only) while it is open, and the PC shows a Windows notification. Under `auto_approve` for this agent within limits, it is queued with no tap (ADR-0023).
3. When the printer is free the job is delivered (`job.prepare`: the bridge reads the file from the server over 127.0.0.1). Under `always_ask`, if the printer requires it, a person confirms "bed is clear". Under `auto_approve` the standing acknowledgment applies. The server mints a signed approval token (ADR-0015, ADR-0023), and the Device Hub sends `job.start` with `id`, `expires_at` (default 60 s) and the token.
4. Bridge local gate re-checks: command not expired or duplicated, token valid for this job and printer, bed-clear present (or, for a standing token, the printer's "Allow auto-approve" tick set in the tray), printer idle, temperatures within caps, G-code scan passed. Then it starts and acks. A retryable rejection (e.g. not idle) sends the job back to the queue for a fresh command later.
5. Telemetry streams back to the app and the agent.

### Outage mid-print
- **The server stops** (crash, restart or update): USB prints keep streaming from the bridge's local job cache (`on_server_disconnect: continue`, the default). Wi-Fi printers already hold the file. The tray restarts the server; updates are never applied mid-print.
- The bridge buffers telemetry. On reconnect it sends a full state snapshot; the server reconciles. Commands that expired meanwhile are rejected, never replayed.
- **The PC loses its internet:** printing, the app and approvals carry on over the PC and the local network. Only the Assistant stops, because it needs the model API, unless its model runs on the PC or the local network (ADR-0038).

### File → print
In v1 a print job starts from an uploaded file: ready G-code, or a model the server slices with the user's slicer. A **print job** goes `draft → slicing → ready → awaiting_approval → queued → delivering → awaiting_bed_clear (if required) → starting → printing → completed | failed | cancelled | not_delivered`. A **design** (Photos → CAD, ADR-0031) turns photos, a description with measurements, or an uploaded model into a printable part through the Python workers; an approved design version is sliced and becomes a print job. The state machines are defined in `docs/specs/job-lifecycle.md`, which is authoritative.

### Photos → CAD (P1)
Specified in `docs/specs/photos-to-cad.md` (the flow, the scale card, the compute tiers), `docs/specs/design-document.md` (the JSON feature tree), `docs/specs/worker-protocol.md` (the workers) and `docs/specs/projects.md` (where it is all kept).
1. In the chat the Assistant starts a design (`create_design`) in a project, from photos, an uploaded model, or a description with measurements.
2. **Photos:** the person prints the scale card (CCTag markers), puts the object on it and takes 20–200 photos in the capture card; they go to the PC over the paired connection only. The engine pack (our own build of AliceVision, optional; ADR-0034) reconstructs a mesh in mm, by the PC's compute tier: `cuda` full quality; `other_gpu` and `cpu` a coarse draft on the processor, which the Assistant says before the scan. The mesh worker checks the scale, removes the ground and repairs it.
3. **Intake:** one round of questions: purpose, replicate or remodel, material, the exact dimensions, the printer. The chosen printer's effective profile (`printers-api.md`) is the target; with none chosen, the largest of the person's printers, and the Assistant says so.
4. **Modeling:** the Assistant writes a design document (JSON data, never code) and the CAD worker (build123d on Open CASCADE) builds a version: STEP, STL, 3MF, a 3D preview, key dimensions. A part larger than the target is split into pieces with pins, dowels or dovetails, which the Assistant explains.
5. **Review and approval:** the app shows the version in 3D; changes are new versions. The person approves a version with a human-only tap; no agent can.
6. **Print:** `slice` makes a print job from the approved version (or one piece) with the user's installed slicer and the printer's effective profile; from there it is the ordinary print path above, with its own approval.
Workers run in Windows job objects with no network, no secrets and limits on time, memory and disk; nothing in this flow touches a printer until a print job does.

## 5. Deployment (v1)
| Component | Where |
|---|---|
| Windows app (Tauri) with the bridge core | The user's Windows PC, from the installer on the GitHub release; it updates itself from GitHub's latest release, signed, never mid-print (ADR-0036, `specs/releases.md`). No server of ours anywhere |
| services/api (`refab-api`: API, MCP server, Device Hub, policy, Assistant adapter) | The same PC, as a child process the tray app supervises (start, restart, health check, logs) |
| Database | SQLite, in the app's data folder (`%LOCALAPPDATA%\Refab Data`, ADR-0044) |
| Files | A files folder next to the database (models, G-code, photos) |
| Secrets | Windows DPAPI |
| Slicer | The one the user installed; Refab never bundles or downloads it |
| Mobile app | Google Play |

### Local only (ADR-0028)
**Processes.** One install, two processes. The tray app hosts the bridge core and starts `refab-api` as its child process. The bridge connects to the server over 127.0.0.1 with the unchanged protocol and tokens (`specs/bridge-hub-protocol.md`). The tray gives the bridge the pairing code itself, so nobody types it.

**Network.**
- The server listens on 127.0.0.1 for the bridge, the tray and agents on the PC.
- For phones it also listens on the PC's private local network, over HTTPS with its own certificate, behind a Windows Firewall rule for private networks only.
- It never listens on a public interface for TCP. The one exception is the remote link (ADR-0055, `specs/remote-link.md`): off by default, a stealth UDP port for paired phones on any network, direct with no relay, which alone may map a router port. The hub, the MCP server and the bridge's file downloads are served on 127.0.0.1 only.
- Two listeners: loopback (plain HTTP, `127.0.0.1` at `REFAB_LISTEN_ADDR`'s port) accepts only the tray's credential and agent grant tokens, from a loopback peer; the local-network listener (HTTPS on `REFAB_LAN_ADDR`, off until the tray first pairs a phone) accepts only phone credentials and the pairing request, and serves only `/healthz` and the `/v1/…` API. The tray starts the server and reads its `ready` message, with the tray's per-start credential, over the supervision channel (`specs/supervision-channel.md`).
- The phone works on the same network as the PC, and from any network over the remote link when a person turns it on.
- The only outbound traffic is to the model API (when the Assistant is used), the update check, and, while the remote link is on, STUN servers and Mainline DHT nodes (public addresses only).

**People, phones and agents.**
- A person is someone at the PC using the tray, or someone holding a paired phone.
- A phone pairs by scanning a QR code in the tray: the PC's local address, a one-time code valid 10 minutes, and the server certificate's fingerprint, which the phone pins. The tray lists paired phones and can remove any of them. An unpaired client gets nothing. The full rules are in `specs/safety-policy.md`, "Phone pairing and agent credentials".
- Each agent on the PC connects with an agent grant created in the tray: scopes, a printer allow-list, and a token shown once and stored only as a hash.
- The Assistant runs in the server and uses the user's own model API key, entered once in a secure input and held with DPAPI.

**Approvals.** Approval tokens are signed by the server's key, held with DPAPI. Auto-approve needs two switches: the approval mode, set by a person in the app or the tray, and the "Allow auto-approve" tick, which exists only in the tray on the PC.

**Data.** One SQLite database and a files folder on the PC, in the server's data folder (`REFAB_DATA_DIR`, default `%LOCALAPPDATA%\Refab Data`, beside the install folder; ADR-0044): `refab.db`, `files/` and `secrets/` (DPAPI blobs). The job state machine lives in SQLite. Back-up and export are the user's files.

**Server process.** `refab-api serve --supervised` listens on 127.0.0.1 at `REFAB_LISTEN_ADDR`'s port (default `127.0.0.1:47100`) and, when `REFAB_LAN_ADDR` is set, on that private-network address over HTTPS. It refuses any address that is not loopback or private-network (IPv4 10/8, 172.16/12, 192.168/16; IPv6 fc00::/7), so never `0.0.0.0`, `::`, link-local, shared (100.64/10) or a public address; the local-network listener also refuses loopback. Every route needs a credential, `/healthz` included; the phone's pairing request is the only exception. The server's TLS certificate is self-signed, made at first start, its key held with DPAPI; phones pin its SHA-256 fingerprint from the pairing QR code.

**Notifications.** The app shows events while it is open, and the PC shows Windows notifications. There is no push.

**Not in v1:** push notifications, billing and credits, a hosted MCP server, remote connectors, a browser dashboard served on the network (the Windows app's window is the PC's full UI, ADR-0035).

## 6. Risks and tradeoffs
| Type | Item | Mitigation |
|---|---|---|
| Risk | Bambu changes third-party access again | Isolated driver, labeled beta |
| Risk | Windows sleep / USB power saving breaks USB streaming | Block sleep during prints, detect and warn about USB selective suspend, connection watchdog |
| Risk | Someone else on the Wi-Fi tries to control a printer | Pairing by QR in the tray is required; an unpaired client gets nothing; the listener is private-network only, behind the firewall rule |
| Risk | Another program on the PC, or an agent with shell access, running as the same Windows user, can reach what DPAPI protects for that user, or drive the tray | The bridge gate's limits still hold (caps, idle, G-code scan, expiry and run-once, the fault-resume rule); auto-approve stays off unless a person turned on both switches; only grant agents the access they need |
| Risk | The PC is off, or its disk fails | Prints need the PC on anyway; the app offers export and backup |
| Risk | Assistant usage cost on the user's own model API key | A user-set monthly usage cap; server-side summarisation |
| Risk | Auto-approve starts a print on an uncleared bed | Standing user acknowledgment + the tray's "Allow auto-approve" tick + all bridge limits; faults always need a human (ADR-0023) |
| Risk | A2UI is young; no React Native renderer | Pin spec v1.0, our own renderer tested with the A2UI conformance suite (ADR-0022) |
| Risk | Prompt injection makes an agent request a print | Approval policy + bridge gate: an agent alone cannot start a print unless the user pre-authorized it within limits |
| Risk | Calling an AGPL slicer the user installed | Never bundle or download it; call it unmodified through its command line, as a separate process; legal review before launch |
| Sensitivity | Command expiry window | Default 60 s, configurable |
| Tradeoff | Local only (simple, private, nothing to host) vs access from away from home, push and remote agents | Local only for v1, plus the remote link for paired phones on any network, direct with no relay (ADR-0055) |
| Tradeoff | Phone-signed approvals (stronger) vs complexity | Defer to v2 |
