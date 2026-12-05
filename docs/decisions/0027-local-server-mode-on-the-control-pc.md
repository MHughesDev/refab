# Local server mode: the whole server on the control PC

## Status
Superseded by ADR-0028 (2026-12-02: local only, no cloud, no accounts). Was: Accepted (2026-12-02). How local mode is priced is open (owner decision, see Consequences).

## Context and Problem Statement
The owner wants Refab to be able to run entirely from what is already installed on the user's control machine: the Windows PC that runs the bridge. That means no Refab cloud is needed to print, approve or talk to an agent. The cloud design (ADR-0001, ADR-0025) assumes a hosted API, managed Postgres, R2, a managed identity provider and a cloud secrets manager. How can the same product run on one PC without weakening any safety rule, without a second code base, and without distributing AGPL software?

## Decision Drivers
- D1 physical safety: the same three layers and the same rules in either mode.
- D3 security: printers and the PC are never reachable from the internet (CLAUDE.md rule 4).
- D5 solo-operable: one code base, one set of tests, one rule set.
- Licensing: nothing GPL/AGPL distributed in the bridge installer (docs/licensing.md).

## Considered Options
1. **The same `refab-api` server, shipped in the Windows installer and supervised by the bridge, with a bundled PostgreSQL** (chosen).
2. The same server with SQLite in local mode: smaller, but a second storage code path, and row-level security replaced by application checks.
3. A separate "lite" local server: a second code base and a second rule set.
4. No local mode: cloud only.

## Decision Outcome
Chosen: option 1. It is the only option that keeps one code base and one rule set, and RLS keeps working unchanged.

Each bridge has a **server mode**, `cloud` (default) or `local`. Only a person sets it, in the tray app on that PC; no agent and no `config.sync` can change it. In `local` mode:

- **Server.** The installer includes the `refab-api` binary: the API, Device Hub, policy engine, tool layer, MCP server and Assistant adapter. The bridge supervises it as a child process, with restart, health check and logs.
- **The bridge stays the bridge.** It pairs with the local server exactly as it pairs with the cloud, over the same protocol on a loopback address (`ws://127.0.0.1`, which the link already allows for loopback only). It pins the local server's approval-token keys. The **local gate (layer 2) runs unchanged and separately from the local server's policy (layer 1)**: both layers still check every physical action.
- **Data.** A bundled **PostgreSQL 16** (PostgreSQL License, permissive), bound to `127.0.0.1` only, with its data under `%ProgramData%\Refab`. It runs the same migrations and the same RLS policies, with the same non-owner app role. Files use the `object_store` local filesystem backend.
- **Secrets.** The approval-token signing key, the database password, the user's Anthropic API key (for the Assistant) and the printer access codes are held with Windows **DPAPI**, behind the same `SecretStore` trait the cloud implements with its secrets manager.
- **Identity.** The local server is its own token issuer, behind the same verifier trait as OIDC. A phone joins by scanning a QR code in the tray. The code holds the PC's LAN address, port, a one-time pairing code and the server certificate's fingerprint. The phone pins that fingerprint, and the account owner is created on the PC.
- **Network.**
  - The server listens on the **LAN only**, over HTTPS with its own certificate, which the phone pins as described under Identity. Windows Firewall gets a rule for private networks only.
  - There is never a public listener, never UPnP, and never a router port opened by Refab.
  - **Away from home**, Refab does not provide access in local mode. The user may use their own VPN; that is outside Refab.
  - The server's only outbound traffic is to the model API, when the Assistant is used, and to update checks.
- **Agents.** The Assistant works, using the user's own model API key. The MCP server is served on loopback for agents on the same PC, such as Claude Desktop or Claude Code, and on the LAN behind the same OAuth authorisation. Remote connectors (claude.ai, ChatGPT) need a public URL, so they need `cloud` mode. Human-only actions are unchanged: the app's human-only cards and the tray, never an agent.
- **Slicing.** Local mode uses a slicer **the user has already installed** (OrcaSlicer or PrusaSlicer), called unmodified as a separate process through its command line. Refab never bundles or distributes it. Ready G-code needs no slicer.
- **Workers.**
  - Photos → CAD and any other GPU or Python workers stay cloud-only in v1.
  - In local mode those tools answer "needs cloud mode" instead of failing silently.
- **Notifications.** Push through Firebase needs our cloud credentials, so local mode uses the app's own connection while it is open, plus Windows notifications on the PC. The app says plainly that push is off in local mode.
- **Updates.** The server updates with the bridge installer. Migrations run at start-up, never in the middle of a print.

### Consequences
- **Good:**
  - Prints, approvals and the Assistant work with no Refab cloud at all.
  - Every safety layer, test and rule is shared between the two modes.
  - Nothing AGPL is distributed: the slicer is the user's own.
- **Good:** The cloud design already depends only on interfaces (ADR-0025: a Postgres URL, `object_store`, a token verifier, a secrets interface), so local mode adds implementations, not branches.
- **Bad:**
  - The installer grows by about 30–40 MB for PostgreSQL.
  - A second set of Windows-specific pieces to test: supervision, firewall rule, DPAPI and certificate pinning.
- **Bad:**
  - No push notifications away from home.
  - No remote MCP connectors.
  - No Photos → CAD in local mode in v1.
- **Open (owner):** how local mode relates to the subscription, for example included, a one-time licence, or a lower tier. The licence check, if any, must never block a stop, a cancel or a running print.
- **Follow-ups:**
  - Verify the PostgreSQL Windows binaries' bundled libraries against docs/licensing.md before shipping. OpenSSL 3 is Apache-2.0; ICU, zlib and libxml2 are permissive.
  - Run a legal check that calling a user-installed AGPL slicer through its command line does not make Refab a distributor of it.

## More Information
- Supersedes nothing. It extends ADR-0001 (style), ADR-0002 (outbound bridge, unchanged: the bridge still only connects out) and ADR-0025 (hosting: local mode is a second set of implementations).
- Built in milestone ML (docs/roadmap.md) after M1, as packages ML-01 to ML-05 (docs/plan).
- Extends ADR-0018 with one bridge crate, `refab-local-host` at `apps/bridge/crates/local-host` (supervises the server and PostgreSQL, holds the DPAPI secret store). Among our crates it may depend on `refab-protocol` only; only `refab-bridge-core` names it. `tools/check_boundaries.py` gains the row in ML-01.
- The M1 packages keep the server portable now: no host-specific code, Windows-buildable, and token verification and secrets behind traits.
