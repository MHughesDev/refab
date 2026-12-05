# Local only: one install on the control PC, no cloud, no accounts

## Status
Accepted (2026-12-02). Supersedes ADR-0006, ADR-0008, ADR-0009, ADR-0025 and ADR-0027. Amends ADR-0001, ADR-0002, ADR-0007, ADR-0013, ADR-0015 and ADR-0023 as described below. Amended by ADR-0030 (MIT; how Refab is sold is no longer open), ADR-0031 (Photos → CAD and the Python workers are back in v1) ADR-0032 (Open CASCADE may ship) and ADR-0038 (the Assistant may use Anthropic, any OpenAI-compatible endpoint, or no model).

## Context and Problem Statement
The owner changed the product direction. Refab runs **only on the control PC**: the Windows machine the printers are connected to. There is no Refab cloud, no accounts and no users. The user installs Refab and uses it straight away. Their data stays on that PC.

The design so far assumed a hosted multi-tenant service: managed Postgres with row-level security, an identity provider, cloud secrets, cloud slicing and push. What is the simplest design that keeps every safety rule?

## Decision Drivers
- **Simplicity.** Install and use: no sign-up and no services to run.
- **D1 physical safety.** The three layers, command expiry and run-once, the bridge's local limits, and human-only actions all stay.
- **Security.** Nothing is reachable from the internet. The PC now has to listen on the home network so the phone can reach it, so that listener has to be protected.
- **Reuse.** Keep what is built: protocol, configuration, gate, policy, drivers, cloud link and the A2UI renderer.

## Considered Options
1. **One Windows install holding the tray app, the bridge core and the server, with SQLite and phone pairing** (chosen).
2. The same, but with a bundled PostgreSQL. Without tenants, RLS buys nothing, and a database service adds install and upgrade work.
3. Merge the server into the bridge process. Simpler, but layer 1 and layer 2 would share a process, so one bug or crash could affect both.

## Decision Outcome
Chosen: option 1.

**One install, two processes.** The installer puts one app on the PC: the Tauri tray app (ADR-0019) hosting the bridge core, plus the `refab-api` server as a child process the app supervises. The server holds the policy engine, tool layer, MCP server, Assistant adapter and the hub. The bridge connects to the server over **loopback (127.0.0.1)** with the existing protocol: same pairing, same commands, same tokens. The server's policy (layer 1) and the bridge's gate (layer 2) stay in **separate processes**, and every physical action still passes both, then the firmware (layer 3).

**No accounts, no users.**
- An install is one owner's data: there is no `account_id`, no sign-up and no password.
- Configuration layers become install → location → bridge → printer → job; the account layer becomes the install layer.
- **A person** is someone at the PC using the tray app, or someone holding a **paired phone**.

**Phone pairing (not an account).**
- The tray shows a QR code holding:
  - the PC's local-network address;
  - a one-time code, valid 10 minutes;
  - the fingerprint of the server's own TLS certificate.
- The phone scans it, pins the certificate and gets a device credential.
- The tray lists paired phones, and any one can be removed there.
- Without pairing, anyone on the Wi-Fi could heat or start a printer, so pairing is required. Pairing is the one setup step.

**Data.**
- One **SQLite** database plus a files folder (models, G-code, photos), under the app's data folder on the PC (`%LOCALAPPDATA%\Refab`).
- The job state machine (ADR-0007) lives in SQLite.
- Back-up and export are the user's files.

**Secrets.** Windows DPAPI holds:
- the server's approval-token signing key;
- the TLS key;
- printer access codes;
- phone and agent credentials;
- the user's model API key.

**Network.**
- The server listens on 127.0.0.1 for the bridge and for agents on the PC. For phones it listens on the PC's **private local network** only, over HTTPS with its own certificate, behind a Windows Firewall rule for private networks.
- Never a public listener, never UPnP, never a router port. Printers are still never exposed to the internet.
- The phone works on the same network as the PC; anything further is the user's own VPN.
- The only outbound traffic is to the model API (when the Assistant is used) and the update check.

**Agents.**
- The Refab Assistant runs in the server and uses the **user's own model API key** (Anthropic), entered once in a secure input.
- Outside agents on the PC (Claude Desktop, Claude Code, others) connect to the local MCP server:
  - over stdio, launched with a grant token;
  - or over HTTP on loopback with a bearer token.
- Each connection is an **agent grant created in the tray** (human-only), with scopes, a printer allow-list, a token shown once, and revocation.
- Remote connectors (claude.ai, ChatGPT) need a public URL and are out of scope.
- One tool layer for every agent (ADR-0021) and human-only actions (ADR-0022) are unchanged.

**Approvals and auto-approve.**
- Tokens (ADR-0015) are signed by the server's key and pinned by the bridge at loopback pairing.
- Auto-approve (ADR-0023) still needs two switches:
  - the approval mode, set by a person in the app or tray;
  - the **"Allow auto-approve" tick, which exists only in the tray on the PC**.
- A paired phone alone can't enable auto-approve; someone has to be at the PC.

**Slicing.**
- Ready G-code works as is.
- Otherwise Refab calls a slicer the **user installed** (OrcaSlicer or PrusaSlicer), unmodified, through its command line. Refab never bundles or downloads it.

**Removed from v1:**
- push notifications, replaced by the app while it is open plus Windows notifications;
- Photos → CAD and the Python workers;
- billing and credits;
- the hosted MCP server;
- the web dashboard.

**Licensing.** Everything Refab ships now runs on the user's PC, so all of it is distributed: nothing GPL, LGPL or AGPL anywhere in what we ship, server included. MPL-2.0 is allowed (file-level). The cloud-only exceptions in docs/licensing.md no longer apply.

### Consequences
- **Good:**
  - Install and use; no Refab hosting costs; the user's data never leaves their PC (apart from the conversation sent to the model API).
  - Built code stays: protocol, configuration, gate, policy, drivers, link and renderer.
- **Bad:**
  - No access from away from home.
  - No push notifications.
  - No remote agents.
  - No Photos → CAD in v1.
- **Bad:** The PC must be on for anything to work. Its data is only as safe as the PC, so the app offers export.
- **Changed safety wording.** "Bridges only make outbound connections" becomes: the bridge still only connects out, to 127.0.0.1. The server listens only on loopback and the private local network, never on a public interface. CLAUDE.md is updated to match.
- **Open (owner):** how Refab is sold without accounts, e.g. one-time licence or free.
- **Code to adapt:**
  - `refab-config`: the account layer becomes the install layer, and `account_id` is removed from views.
  - `refab-policy`: the "authenticated actor" check becomes "a person at the PC or a paired phone, or a grant".
  - The protocol's token field `account_id` is kept as a fixed install ID, so the encoding and its test vectors don't change.
  - Each is done by the package that next touches it, recorded in docs/plan.

## More Information
- Amends ADR-0001 (the modular monolith now runs on the PC), ADR-0002 (the bridge's outbound WebSocket goes to 127.0.0.1), ADR-0007 (SQLite), ADR-0013 (every shipped component is distributed), ADR-0015 (the server signs) and ADR-0023 (the app setting plus the tray tick).
- New dependencies such as SQLite (public domain) and its Rust bindings are checked against docs/licensing.md by the package that adds them.
