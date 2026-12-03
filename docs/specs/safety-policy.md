# Safety and approval policy (draft v0)

Physical actions are enforced in three layers (ADR-0005): **server policy → bridge local gate → printer firmware.** A request must pass every layer. Refab is one install on the control PC (ADR-0028). Layer 1 runs in the server (`refab-api`). Layer 2 runs in the bridge core, inside the tray app. They are two separate processes, and the bridge gate checks every command again, whatever the server decided. The same rules apply to every agent: the in-app Refab Assistant and outside MCP agents on the PC call one tool layer and have identical powers (ADR-0021).

## Action classes
| Class | Examples | Default rule |
|---|---|---|
| Observe | status, telemetry, camera | Allowed for granted scopes |
| Prepare | upload model, slice, queue | Allowed for granted scopes |
| **Start** | start a queued print | **A human tap** (`always_ask`), unless the printer is in `auto_approve` for this agent and every limit holds (see Approval modes) |
| Control | pause, cancel, emergency stop | Allowed (stopping is the safe direction) |
| Resume | resume a paused print | Allowed after a plain pause; **after a fault, a human tap always**, in every mode |
| Heat / move | set temperature, home, jog | Scope-gated, within caps, printer must be idle or paused |
| Raw G-code | arbitrary commands | Off by default; user opt-in per printer |

## Human-only actions
A **person** is someone at the PC using the tray app, or someone holding a paired phone (see "Phone pairing and agent credentials"). These actions never pass through any agent, including the Assistant (ADR-0021, ADR-0022). In the app they are human-only cards whose taps go straight to the server's HTTP API with the phone's device credential. In the tray they are the tray's own controls, which call the server over 127.0.0.1 with the tray's own credential.
- Approve / Deny, bed-clear confirmation, Cancel, Stop Printer, the kill switch.
- Approving a design version for printing (P1; see "Designs (P1)").
- Safety and permission settings, including the approval mode and its limits: every key of class `safety` (`configuration.md`, "Classes: set-up and safety"). An agent may propose one; only the person's tap on the human-only `SettingsCard` saves it (see "Setting classes").
- **Tray only:** the "Allow auto-approve" tick for each printer, pairing and removing phones, and creating, editing and revoking agent grants. A paired phone cannot do these.
- Printer access codes, the model API key, pairing codes and every other secret (a secure input card in the app, or the tray; never chat text, never visible to a model).

For Cancel and Stop Printer, "human-only" means the person's own button never depends on an agent: an agent cannot hide, remove or press it, and the Cancel on a print-progress card is always the human-only control. Agents may still pause or cancel through their own `pause_job`/`cancel_job` tools, because stopping is the safe direction (Control class).

In the app the human-only cards are A2UI `rendererOnly` functions that require user activation (ADR-0022). React Native has no browser user-activation signal, so the renderer makes its own: a one-shot activation created from the press event of the card's own button, valid for 2 seconds, which is the only way the human-only gate calls the API. An agent message that names a human-only function, or sets anything on a human-only card besides its IDs, is rejected and not shown.

The server refuses every human-only request made with an agent grant token, on any address.

An agent tool that asks to change any of these gets a refusal that points to the setting in the app or the tray (`settings_change_refused`, see `mcp-tools.md`).

## Phone pairing and agent credentials
The server answers only these callers: the tray, a paired phone, an agent with a grant token, and the bridge, which pairs as a device (`bridge-hub-protocol.md`). Being on the same network, or on the same PC, grants nothing by itself. The tray's own credential is made fresh by the server at each start: at least 32 random bytes, handed only to the tray that started it, over the supervision channel (the child process's pipes, `supervision-channel.md`), and never written to disk. The server keeps only its hash, in memory; a restart of the server makes a new one and the old one stops working. This is as strong as a credential created at install and held with DPAPI, and simpler: only the parent process can read the pipe, there is nothing on disk to steal or to protect, and it never outlives the server.

**Two listeners.** The server listens on two sockets (`architecture.md`, "Local only"):
- **Loopback** (`127.0.0.1`, plain HTTP): the bridge, the tray and agents on the PC. The tray's credential and agent grant tokens are accepted only here, and only from a loopback peer.
- **Local network** (one private-network address, HTTPS with the server's own certificate): phones. Only a phone's device credential is accepted here, and the pairing request is the only one served without it. It serves `/healthz` and the `/v1/…` API only: the hub's endpoints (`/devices/…`, `/hub`), the MCP endpoint and the bridge's file downloads (`/v1/bridge-files/…`) are never served on it (`404`). It is off until the tray turns it on, which the tray does when a person first asks to pair a phone (the setting `REFAB_LAN_ADDR`, `supervision-channel.md`). It never binds `0.0.0.0`, `::`, a loopback, link-local, shared (100.64/10) or public address: only IPv4 10/8, 172.16/12, 192.168/16 or IPv6 fc00::/7.

The server's certificate is self-signed, made at its first start (ECDSA P-256), and its private key is held with DPAPI. The phone does not check names or a chain: it checks only the fingerprint, the SHA-256 of the DER certificate, so the certificate stays valid when the PC's address changes.

**Pairing a phone.**
- A person at the PC asks the tray to pair a phone. The tray shows a QR code holding:
  - the PC's private local-network address and the server's port;
  - a one-time pairing code;
  - the SHA-256 fingerprint of the server's own TLS certificate.
- **QR payload, exactly:** `refab://pair?v=1&a=<host:port>&c=<code>&f=<fingerprint>`, with the parameters in this order and nothing else.
  - `v`: the payload version, `1`. A phone refuses a version it does not know.
  - `a`: the local-network listener's address, `192.168.1.20:47101`; an IPv6 address in brackets, `[fd12::1]:47101`.
  - `c`: the code, 32 lower-case hex characters (16 random bytes).
  - `f`: the certificate fingerprint, 64 lower-case hex characters.

  The tray gets it from the server, `POST /v1/pairing/qr` (tray only) → `{payload, expires_at}`; without a local-network listener the answer is `409 lan_off`.
- The code is valid for 10 minutes and works once. A used, expired or unknown code gets the same refusal. Showing a new QR code cancels any unused code. Attempts are rate-limited: at most 10 a minute from one address and 30 a minute in all; more get `429 rate_limited`, whatever the code.
- The phone connects over HTTPS to that address and accepts the server only if its certificate matches the fingerprint. It pins that fingerprint and never trusts another certificate for this server.
- The phone sends the code and receives its **device credential**: `POST /v1/pairing/claim` `{code, name}` (`name`: 1–64 characters, how the tray lists the phone) → `201 {phone_id, credential}`. A used, expired or unknown code gets `403 invalid_code`. The credential holds 32 random bytes (`rfp.<phone_id>.<64 hex>`); the phone sends it as `Authorization: Bearer` on every request. The phone keeps it in its secure storage. The server keeps only a hash of it (SHA-256, compared in constant time), held with DPAPI, and never shows it again.
- Each paired phone gets a person ID (`usr_…`) at pairing.
- The tray lists every paired phone (name, when it was paired, last seen): `GET /v1/phones`. A person at the PC can rename one (`PATCH /v1/phones/{phone_id}` `{name}`) or remove any of them there (`DELETE /v1/phones/{phone_id}`). Removal invalidates the credential at once and closes that phone's connections. These three are tray only, like the QR code: a phone gets `403 tray_only` and an agent `403 human_only`.

**An unpaired client gets nothing.** On the local-network listener, every request except the pairing request is refused (`401`) without data: no printer list, no status, no camera, no settings, not even `/healthz`. The same holds on 127.0.0.1: a request without a valid credential gets nothing, except the bridge's pairing requests, which need a pairing code from the tray. A credential presented on the wrong listener (a phone's on 127.0.0.1, the tray's or an agent's on the local network) is refused like an unknown one.

**Agent credentials.**
- Each outside agent on the PC connects with an **agent grant** that a person creates in the tray: a name, scopes, a printer allow-list (`configuration.md`, "Agent grants").
- Creating a grant makes a **grant token**. The tray shows it once, to copy into the agent's settings. The server stores only its hash; the token is never shown again. A lost token is revoked in the tray and replaced by a new grant token.
  - `POST /v1/grants` `{name, scopes, printers?}` → `201 {grant, token}`: the only time the token is shown.
  - `POST /v1/grants/{agent_id}/token` → `200 {token}`: a new token for the grant; the old one is refused at once.
  - `PATCH /v1/grants/{agent_id}` `{"revoked": true}` revokes the grant and deletes its token's hash; other fields are edited the same way.
  - All three are tray only: a phone gets `403 tray_only` and an agent `403 human_only`.
  - The token holds 32 random bytes (`rfa.<agent_id>.<64 hex>`). Its hash (SHA-256, compared in constant time) is held with DPAPI.
- The agent uses the token over stdio (the MCP server is started with it) or as a bearer token over HTTP on 127.0.0.1. The MCP server is never served on the local-network listener.
- The Assistant acts under its own grant, created at install and managed in the tray like any other. It runs inside the server, so its grant has no token (`409 assistant_has_no_token`).

## Approval modes
Set per printer, by a person only (ADR-0023):
- **`always_ask`** (default): every start needs a human tap on an approval card. If the printer requires bed-clear, the person confirms it at start time (ADR-0015).
- **`auto_approve`**: starts of queued jobs from the allowed agents happen without a tap, inside the printer's auto-approve limits:
  - allowed agents (the Refab Assistant, or an agent on the PC such as Claude Desktop or Claude Code; each is an agent grant);
  - allowed materials;
  - max nozzle and max bed temperature, never above the printer's hard caps;
  - max print duration;
  - allowed hours (for example, overnight allowed or not).

  A job outside any limit falls back to asking. The approval request goes to the app and to a Windows notification on the PC, and the agent is told which limit failed.

Turning `auto_approve` on requires a person to accept a **standing bed-clear acknowledgment**: "I'm responsible for keeping this printer's bed clear." It is recorded with the person (the tray or the paired phone), the printer and the time, and under `auto_approve` it replaces the per-print bed-clear confirmation. It is cleared whenever auto-approve is turned off.

`auto_approve` takes effect only if a person has **also** ticked "Allow auto-approve" for that printer in the tray on the PC. That **local opt-in** exists only in the tray. The bridge core stores it, reports it to the server read-only, and never takes it from `config.sync`. The server cannot write it. The app shows both switches ("mode: on · PC: off"). A paired phone alone can therefore never enable auto-approve: someone has to be at the PC.

Auto-approve covers **starting queued jobs only**. It never bypasses the bridge's local limits, command expiry and run-once, firmware protections, the fault-resume rule, or the kill switch.

## Server policy (layer 1)
Checks, in order: authenticated actor → agent grant scopes (and not suspended by the kill switch) → printer in the grant's allow-list → printer enabled and within schedule/quiet hours → job fits printer (bed size, nozzle, loaded material, temperatures within caps) → approval mode (is this agent auto-approved here, and do all limits hold?).

Outcomes: `allow`, `needs_human` (with the reason, e.g. "bed temperature 80 °C is over the 70 °C auto-approve limit"), or `refuse` (with the reason). Every outcome is written to the activity log.

**What each check covers (v0, `refab-policy`).** The engine is pure. The API passes in the actor, the action, the printer's resolved settings, its last reported state and local auto-approve opt-in, whether the kill switch is engaged, `now`, and the UTC offset of the install's time zone at `now`. The first check that does not pass decides the outcome; its reason names the setting or limit involved.
1. **Authenticated actor:** a person (the tray, or a paired phone that has not been removed), or an agent grant that is not revoked.
2. **Scopes:** the grant's effective scopes hold the action's scope: `view` to observe, `design`, `prepare`, `print` to start, `control` to pause, cancel, resume, heat and move, `raw_gcode`. A suspended grant, and every grant while the kill switch is engaged, keeps only `view` (`suspended_by_kill_switch`). Human-only actions are refused to every agent (`human_only`); a settings or grant change gets `settings_change_refused` with a pointer to the setting in the app or tray. A person holds every scope. A tray-only action (the "Allow auto-approve" tick, pairing or removing a phone, creating, editing or revoking a grant) is refused to a paired phone (`tray_only`), with a pointer to the tray; the person can do it in the tray on the PC.
3. **Allow-list:** the printer exists on this install and is in the grant's `printers` (`null` = every printer).
4. **Enabled and schedule:** a start, resume, heat, move or raw G-code needs `identity.enabled`, and from M2 a network printer not held for an identity check (`identity_check`; "Network printers (M2)"). Heat, move and raw G-code need the printer idle or paused, and a resume needs it paused. A start needs the local time inside `queue.schedule` (if set) and outside quiet hours that have `no_starts`; with such a window set and no time zone known, the start is refused. A start is not refused because the printer is busy: the queue waits, and the token is minted only once the printer is idle (below).
5. **Fits the printer:** the action is in `safety.allowed_remote_actions` (raw G-code: `safety.raw_gcode_allowed`). A heater target is within its effective cap; an unknown cap refuses heating and starts, and a target of 0 (off) is always within it. A job's temperatures are within the caps, its nozzle diameter is the printer's, its extents fit the build volume, and its material is loaded. A job over a cap, too large or sliced for another nozzle is refused; a material that is not loaded, or a size, nozzle or loaded material that is not known, needs a person.
6. **Approval mode:** a start, or a resume after a fault, is allowed with a person's approval of it (or when the actor is a person). Otherwise a start is `needs_human`, unless the printer is in `auto_approve` with its acknowledgment, the agent is on its list, the local opt-in is ticked, and the material, temperatures, duration and the local hour are inside the limits; then it is allowed with a `standing` approval naming those limits. Under `auto_approve` a start is also `needs_human` (`unconfirmed_setup_value`, naming the key) while a policy-relied set-up value is an agent's that no person has confirmed (see "Setting classes"). If the time zone is unknown, allowed hours cannot hold. A resume after a fault is `needs_human` in every mode; a resume after a plain pause needs only `control`.

**Approval tokens (ADR-0015, ADR-0023).** Approving a job lets it be queued. The **approval token** is minted when the job is about to start: the file is in the bridge cache with a matching hash and the printer is idle. Then:
- under `always_ask`, after a person's tap, and, if the printer requires it, a fresh "bed is clear" confirmation;
- under `auto_approve`, from the standing policy, with no tap.

The token is signed by the server (Ed25519; the private key is held with DPAPI on the PC, ADR-0028). It binds `token_id`, `account_id` (a fixed ID for this install; there are no accounts, but the claim and its encoding are kept), `device_id`, `printer_id`, `job_id`, `gcode_sha256`, `approval` (`human {by_user, at}` or `standing {ack_by_user, ack_at, limits}`), `bed_clear` (a per-print confirmation `{by_user, at}`, or the standing acknowledgment, or absent), `issued_at` and `expires_at` (at most 10 minutes). The `usr_…` IDs in `by_user` and `ack_by_user` name the person who acted: the tray has one fixed ID, and each paired phone gets its own at pairing. `job.start` carries it, and so does `job.resume` after a fault. A rejected start is never replayed. A retry is a new command with a new ID, expiry and token, and the policy is re-checked as it stands then.

## Bridge local gate (layer 2)
Before executing any command, the bridge checks, in this order:

**Stop-direction commands** are `job.pause`, `job.cancel`, `printer.emergency_stop`, and `printer.set_temperature` with a target of 0, which turns a heater off. Rules 1 (expiry) and 2 (dedupe) apply to them; rules 3, 4, 5, 8 and 9 never refuse them (they are always allowed). A heater can therefore be turned off while printing, under clock skew, and before the first `config.sync`.

1. **Expiry:** not expired, and lifetime (`expires_at − ts`) at most 10 minutes (ADR-0016). Applies to every command, stop-direction ones too: a stale cancel must not stop a later print.
2. **Dedupe:** the ID has not been seen. IDs are kept on disk for 24 h (ADR-0016). A store that cannot be read or written fails closed, except for stop-direction commands (see below).
3. **Clock:** the measured offset from hub time is known and within 30 s; otherwise heat, move, start and resume are refused (stop-direction commands are not).
4. **Synced settings:** before the first `config.sync`, everything that heats, moves, starts or resumes is refused; stop-direction commands are always allowed. The bridge never loosens a limit based on unsynced data.
5. **Allowed command set:** the command type is in the printer's allowed remote actions; raw G-code only if a person enabled it for that printer. Stop-direction commands are always allowed.
6. **Token** (on `job.start`, and on `job.resume` after a fault): signature valid against a key pinned at pairing; `device_id`, `printer_id`, `job_id` and `gcode_sha256` match; not expired; `token_id` not used before.
7. **Bed-clear and auto-approve:** if the printer requires bed-clear, the token carries a per-print confirmation from a person, or it is a `standing` token and the printer's **local auto-approve opt-in** is ticked in the tray on this PC. Whatever the printer's bed-clear setting, a `standing` token is rejected (`auto_approve_not_allowed_locally`) unless the local opt-in is ticked **and** the last `config.sync` says the printer is in `auto_approve`. Either switch being off is enough to refuse.
8. **Printer state:** idle for a start; idle or paused for heat and move, and for raw G-code (`printer.gcode` can heat and move, so it is heat/move class here); turning a heater off is stop-direction and allowed in any state. **Fault resume:** if the bridge paused the print because of a fault (filament runout, thermal warning, printer error, failed-print detection, or a USB print interrupted by a bridge restart or sleep), or the print was paused on the printer itself (its screen or button: someone may be working at the bed), `job.resume` needs a `human` token.
9. **Temperature caps:** requested temperatures ≤ the user's caps and the printer's maximum. A cap that is unknown refuses any target above 0, and a start needs both the nozzle and the bed cap known. There is no chamber cap in v0, so any chamber target above 0 is refused. A target of 0 (heater off) is always allowed.
10. **G-code scan** of the job file: hash matches `job.prepare`; temperatures within caps, and for a `standing` token also within the lower of the token's stated limits and the printer's own auto-approve limits from the last `config.sync` (`auto_approve.max_nozzle_c` and `max_bed_c`, where `null` means up to the cap), so a token minted with looser limits is still caught; if those limits resolve to unknown, the start is refused (`gcode_scan`); no disallowed commands. The exact list (M1-01):
    - **Temperatures:** `M104`, `M109` (`S`, `R`, `B`) are checked against the nozzle cap, `M140`, `M190` (`S`, `R`) against the bed cap, and `M141`, `M191` (`S`, `R`) against the chamber cap, which is unknown in v0, so any chamber target above 0 is refused; for a `standing` token the lower of the token's and the synced auto-approve `max_nozzle_c` and `max_bed_c` also applies. A temperature that is not a plain decimal number, an `I` (material preset) parameter, or a target above 0 while its cap is unknown is refused. `T` selects a tool and is not a temperature.
    - **Always refused**, even with raw G-code on: `M997` (firmware update); `M28`, `M29`, `M30`, `M928` (write, delete or log to a file on the printer's storage); `M23`, `M24`, `M32` (select or start a file on the printer's storage, which the scan has not seen).
    - **Refused unless the user turned on raw G-code for the printer** (`safety.raw_gcode_allowed`): `M500`, `M501`, `M502` (save, load, factory-reset the EEPROM settings); `M92`, `M206`, `M301`, `M304`, `M306`, `M851` (firmware settings); `M303` (PID autotune; its target is still checked against the cap of the heater it names); `M112` (emergency stop inside a file); `M999` (restart after a stop); `M540`, `M413`, `M211`, `M302`, `M121` (endstop abort, power-loss recovery, software endstops, cold extrusion, endstops off: they change safety behaviour). `M503` (report settings) is read-only and allowed. The motion limits `M201`, `M203`, `M204` and `M205` are allowed: slicers emit them routinely, they change runtime limits only, and saving them needs `M500`, which is refused.
    - **Reading lines:** `;` comments and a trailing `*` checksum are ignored, as is a leading `N` line number; text in parentheses is read, not ignored; letters are read in any case; a code may have a space after its letter and leading zeros (`m 0500` is `M500`); every `G` or `M` code on a line is checked, not only the first. The text after `M117`, `M118` and `M16` is a message and is not read. A line whose command part (before `;`) is over 4096 bytes, a read error, or a file that does not match its hash fails the scan.
    - A raw `printer.gcode` line goes through the same check (rule 5 has already required raw G-code on): an always-refused code is `not_allowed`, a temperature over a cap or not readable is `over_cap`.

A rejection is acked with its reason. The reason tells the server whether the job may be retried with a fresh command (`printer_not_idle`, `clock_skew`, `settings_not_synced`) or has failed (`gcode_scan`, `token_invalid`, `auto_approve_not_allowed_locally`, `not_allowed`, `over_cap`, `malformed`). `token_invalid` also covers a start whose token lacks a required per-print bed-clear (rule 7) and a fault resume with a `standing` token or none (rule 8). `malformed` is a message that does not parse; it is acked by the ID read from it where possible. If the bridge's dedupe store cannot be read at start-up (missing or corrupt), cannot be read later, or cannot record an ID, the bridge cannot prove a command is new: the command is acked `duplicate` (rule 2) and never executed; after a lost store this applies to every command whose `ts` is before the bridge's start, and to every token issued before it (`token_invalid`). Stop-direction commands are the exception: a store failure never blocks stopping. One that has not expired still runs, and the bridge keeps its ID in memory so it runs once; expiry still bounds any replay, and a repeated stop is the safe direction. An ID the store already holds is still a `duplicate`.

## Network printers (M2)
ADR-0045; the rules in full are in `printers-api.md` and `bridge-hub-protocol.md`, "Network printers (M2)".
- **Rule 4.** The bridge connects to a network printer only at a private-network address (IPv4 10/8, 172.16/12, 192.168/16; IPv6 fc00::/7), after its own lookup, with no second lookup, no redirect and no proxy, and never to the server's own listeners. It never listens: discovery is one-shot mDNS from an ephemeral port, and there is no subnet sweep. A typed address is probed only at a person's request.
- **Rule 5 and rule 6.** A network printer's API key is its access code: typed only in human-only UI, relayed once, stored by the bridge with DPAPI, sent only in `X-Api-Key` to the checked address, never stored, logged or answered by the server, never in a tool's input or output. An agent never names an address, probes, gives a key, changes a connection or confirms an identity; it may add a found, checked network printer that needs no key, which starts in `always_ask` with unknown caps.
- **Identity.** A Moonraker at its stored address that reports another identity is never driven. An OctoPrint whose reported firmware name, machine type or build volume changed is held (`identity_check`): no start, heat, move or raw G-code until a person confirms it. Following a printer to a new address is a person's tap. Each of these, and any connection change, turns auto-approve off on that printer.
- **Caps.** A maximum the printer reports (Klipper's `max_temp`) only lowers a cap: without a person's value the cap is unknown, and the bridge and the policy refuse heating and starts.

## Printer firmware (layer 3)
Thermal runaway protection and endstops are the printer's job. The onboarding warns if firmware reports thermal protection disabled (where detectable).

## After-print and failure behavior (user settings)
- After print: cool down + motors off (default).
- **Server disconnect** (the bridge loses its connection to the server on the PC: the server process stopped, crashed, is restarting or is being updated): the print **continues** (default, bridge setting `on_server_disconnect`). Losing the internet does not affect printing at all: the bridge, the server and the phone talk over the PC and the local network. USB prints stream from the bridge's local cache; Wi-Fi printers hold the file themselves. The user may choose `pause` instead.
- **Printer error, or the bridge loses the printer** (USB unplugged, serial timeout): pause + notify where the printer allows it (printer setting "on error / disconnect"). This is a fault pause.
- Filament runout: pause + notify (a fault pause).
- After a fault pause, resuming always needs a human tap, in every approval mode (gate rule 8).

## Agent-specific protections
- Agents, including the Assistant, can never change safety settings, the approval mode or its limits, grants or scopes (user-only fields, ADR-0010; every key of class `safety`). Tools that try get a refusal that points to the setting in the app or tray. An agent may change a printer's **set-up** facts only (see "Setting classes").
- **Kill switch** (app or tray, human-only; ADR-0023). It does four things:
  - cancels every running job;
  - holds the queue;
  - turns `auto_approve` off on every printer, which clears the standing acknowledgments;
  - suspends every agent grant except `view`, including the Assistant's.

  A person presses it in the app or in the tray. Agents see the new state on their next call. Nothing restarts until a person re-enables it in the app or the tray.
- **Stop printer** in the app or the tray sends `printer.emergency_stop` (Control class). The tray hosts the bridge core, so its Stop Printer reaches the bridge directly and works even while the server is not running. In both cases the driver sends the halt at once, ahead of anything queued (Marlin `M112`). Firmware without an emergency parser (stock Marlin 1.1.x on the Ender 3) acts on it only after the command it is running, which can be a long homing or heat-and-wait; where the bridge knows this, the app says so next to the Stop button, and the power switch remains the immediate stop. It is separate from cancelling a job, which finishes with the after-print behaviour.
- Every agent action is written to the activity log (actor, tool, printer, result).
- Several agents may use one install at once. The queue runs one job per printer at a time, in order, and each job is checked against its own agent's grant and auto-approve membership.

## Setting classes (ADR-0037)
Every settings key has one class (`configuration.md`, "Classes: set-up and safety"). CLAUDE.md rule 6 is unchanged by it.
- **Safety** keys (caps and what they are read from, the build volume, the approval mode and auto-approve, allowed actions and raw G-code, queue auto-start and schedules, quiet hours, start and end G-code, the connection, anything that picks a program, a path or an address, the Assistant's limits, grants, scopes and every limit on agents) are written only by a person through human-only UI. No tool, route or card action writes one with an agent's credential; the policy refuses it (`settings_change_refused`) whatever the agent, the Assistant included. The `local` "Allow auto-approve" tick stays tray only.
- **Set-up** keys owned by `assistant` (a printer's name and notes, nozzle, hotend, extruder, probe and levelling, bed surface, loaded materials, slicing speeds, calibration records, camera view settings, maintenance reminders) may also be written by an agent, through `update_printer_setup` only (scope `prepare`, so the kill switch suspends it). Such a change records how the printer is: it sends nothing to the printer, heats nothing, moves nothing and starts nothing, and no command or `config.sync` field the bridge gate checks comes from it. Every agent change is a settings version with the agent as actor and the person's words as its reason, shows in the printer's logbook, and the person can undo it.
- **Proposals.** For any key, an agent may call `request_settings_change`. It stores no setting: it stores a **proposal** (the keys, the values now and proposed, the agent's reason) and, for the Assistant, places the human-only `SettingsCard` showing it. Only the person's tap on `Save` applies it, as the person's own change through the human-only route; `Not now` discards it. Every value the card shows comes from the API by the proposal's ID, never from the agent's message. Tray-only fields (the auto-approve tick, grants, phones) are never stored as proposals: the answer points to the Windows app. A secret is never proposed: the answer points to the secure input, and any value the agent sent is dropped, never stored or logged.
- **What the policy trusts (check 5).** The policy reads two set-up keys to decide a start: the nozzle diameter (`machine.nozzle_diameter_mm`) and the loaded material (`materials_loaded`).
  - Under `always_ask`, an agent's value is used, and the approval card shows its source (`Told the Assistant`) beside it. Approving the start confirms the values the card showed.
  - Under `auto_approve` (M2), a start is `needs_human` (`unconfirmed_setup_value`, naming the key) while either value was last written by an agent and no person has confirmed it since. A person confirms with one tap on the printer's page (`POST /v1/settings/printer/{printer_id}/confirm`, human-only), or by approving any start that shows it. A later agent change clears the confirmation.
  - Detected values (`detection`) and a person's values need no confirmation. The bridge's limits (caps, idle, allowed set, scan, bed-clear) are not read from set-up keys and are unchanged.
- **Undo and confirm are a person's.** Undoing an agent's change and confirming a value are human-only routes (`printers-api.md`); an agent credential gets `403 human_only`. An agent corrects its own set-up change with a new `update_printer_setup`, which is logged and undoable like the first.

## Designs (P1)
Photos → CAD (ADR-0031; `photos-to-cad.md`). Designing never touches a printer; what reaches a printer is a print job, and it goes through every layer above like any other.
- **The `design` scope** lets an agent start and revise designs, answer intake, measure and render, upload files, and create projects and add notes to them (`mcp-tools.md`, "Design tools"). It is Prepare class at most: no design tool sends a command to a bridge, heats, moves or starts anything. A design becomes a print only through `slice` (`prepare`, and only from an approved version) and then `request_print` (`print`), under the approval mode, the G-code scan and the bridge's gate.
- **Approving a design version is human-only** (see "Human-only actions"): the `ApproveDesignButton` in the app, the tray, or the design's page in the app's Projects, through `POST /v1/design-versions/{version_id}/approve`. No tool approves a version, the route refuses an agent credential (`403 human_only`), and the socket refuses `approveDesign`. The approval records the person and the SHA-256 of every design output of the version (its STEP, STL, 3MF, each piece's STL and the plate; `photos-to-cad.md`, "Approval of a design version"). Slicing a design output, by design or straight by `file_id`, is refused (`design_not_approved`) unless its version is approved and the file still has the recorded hash; a design output is known by the server's link from the file to its version, never by its name, path or role, so it cannot pass for a plain upload. It accepts a shape, not a print: it is not a safety layer, and it never replaces the print approval. An approval is never imported, and a project folder edited outside the server never brings one (`projects.md`).
- **No model-written code runs.** A design is a design document (`design-document.md`): JSON data in a closed schema (every object `additionalProperties: false`, only listed feature types, values that are numbers, parameter names or a fixed set of arithmetic operations). The server checks it against the schema before storing it; the CAD worker checks it again and builds it with fixed code that maps each feature to a kernel call. Nothing in a document is evaluated, imported, run or used as a path. No tool takes code, a script, a command, a module name or a file path. A document outside the schema is refused (`design_invalid`) and nothing is stored.
- **Workers are fenced** (`worker-protocol.md`): each run is a process in its own Windows job object with time, memory and disk limits; it gets no network (firewall rules and an audit hook), no credential, no secret, no route to the bridge or the printers, and only copies of its inputs; its outputs are checked by path and hash before the server keeps them. A worker that fails, hangs or misbehaves fails its run and nothing else.
- **A person's own routes**: photos and finishing a capture, abandoning a design, the compute tier pin and detection, and every project change except creating one and adding a note (rename, archive, export, import, delete, editing or deleting a note) take a person's credential only (`403 human_only` for an agent). The tier pin is not a safety setting; agents read it, a person sets it.
- **Notes are data.** A project's notes (`projects.md`) are facts for the Assistant to read. What a note says never changes a tool, a scope, a grant, a setting or this policy, and nothing reads a note as a credential or an instruction to act.

## The Assistant's model (ADR-0038)
The person chooses the Assistant's model: Anthropic, an OpenAI-compatible endpoint, or none (`configuration.md`, "Assistant"; `app-socket.md`, "Model providers"). This changes where the conversation goes, never what an agent may do: rules 4, 5 and 6 are unchanged and hold for every provider.

**Person-only.** `assistant.provider`, `assistant.base_url` and `assistant.model`, like the Assistant's cap and retention, are `safety` keys: they pick an address Refab sends data to. Only a person writes them, through `PATCH /v1/assistant/settings` from the phone's or the Windows app's Settings (an agent credential gets `403 human_only`). An agent, the Assistant included, can only propose a change with `request_settings_change`, which the person saves in a `SettingsCard`; a proposal carries no key. `POST /v1/assistant/check` (Check connection) is a person's route too.

**Address rules (rule 4).** The server only connects out; nothing here opens a port or listens. For `assistant.base_url`:
- Saving it (`422 invalid_value` with `detail.reason`, nothing changes):
  - An absolute URL with a host, at most 2048 characters (`not_a_url`).
  - The scheme is `https` or `http` (`scheme_not_allowed`).
  - No user name or password (`credentials_in_url`), no query and no fragment (`query_or_fragment`).
  - `http` with an IP address that is not loopback or private-network is refused at once (`http_needs_local_address`); a name is checked when it is used (below).
  - An IP address under "Never" below is refused at once, for any scheme (`address_not_allowed`).
  - Not the server's own loopback or local-network listener (`own_address`).
- **On every connection** (each model request, each Check connection, each list of models), the server resolves the host itself, checks every address it got, and connects only to an address it checked, with no second lookup, so a name cannot change its answer between the check and the connection:
  - **Never**, for any scheme: an unspecified (`0.0.0.0`, `::`), multicast, broadcast or link-local (169.254/16, fe80::/10) address.
  - **`http`**: only loopback (127/8, `::1`) or private-network (IPv4 10/8, 172.16/12, 192.168/16; IPv6 fc00::/7, unique-local). An IPv4-mapped IPv6 address is checked as its IPv4 address. A name with any address outside these is refused whole. Shared (100.64/10) and public addresses need `https`.
  - **`https`**: any address not under "Never", with the certificate checked against the operating system's trust store and the URL's host name. There is no option to skip the check: a local server with a self-signed certificate is reached over `http` on a private address, or with a certificate the PC trusts.
  - An address of the server's own listeners (its IP and port) is refused too, so a name cannot point a model request back at the server.
  - A refused address is never connected to, so nothing is sent to it. The Assistant reports `model_unreachable` (`address_not_allowed`), and Check connection `unreachable`.
- **No redirects.** A `3xx` answer is never followed; it is an error (`redirect`). Model requests use no proxy, no cookies and no stored HTTP state, so the address the server checked is the one it talks to.

**Keys bound to their origin (rule 5).**
- Two secrets, each used only by its own provider: `model-api-key` goes only to `https://api.anthropic.com`, and `openai-compatible-api-key` only to the origin it was entered for. Neither is ever sent to the other provider, whatever the address.
- The OpenAI-compatible key is stored with its **origin**: the scheme, the host (as typed, lower-case) and the port (the scheme's default made explicit). A person enters it for the origin of the address saved at that moment (`PUT /v1/secrets/openai-compatible-api-key` with `{value, origin}`; an origin that is not the saved address's is `409 origin_changed`, and nothing is stored).
- Before each request the server compares the saved address's origin with the key's. Only when they are equal does the key go in the `Authorization` header. When the person changes the address to another origin, the key is no longer sent: the Assistant reports `no_api_key` until the person enters a key for the new origin, or removes the key (the new address needs none). A changed address can never send an old key somewhere new; changing it back to the key's own origin sends the key again, to the place it was entered for.
- The comparison is on scheme, host and port only: a path change on the same origin keeps the key.
- Both keys stay DPAPI-encrypted, are never logged, never in a model request body, never in the conversation, never on the socket and never seen by a model or an agent. The OpenAI-compatible key goes only in `Authorization: Bearer`. An error body from the endpoint is never logged or stored, because some providers echo part of the key in it; only its status and `error.type` or `error.code` are kept.

**Safety does not depend on the model.** Any model, local or cloud, weak or hostile, is the Assistant: it has exactly the Assistant grant's scopes, calls only the tool layer, and every call passes the server's policy and the bridge's gate. It cannot approve, confirm bed-clear, stop on the person's behalf, see a secret or change a safety setting, and approvals, Stop and the kill switch never pass through it. A malformed tool call is never run (`app-socket.md`, "The OpenAI-compatible adapter").

**Tests** (server):
- `assistant_provider_keys_are_safety_and_person_only`: `assistant.provider`, `assistant.base_url` and `assistant.model` through `PATCH /v1/assistant/settings` with an agent grant token are `403 human_only`, and through `update_printer_setup` under the Assistant's grant and an outside agent's `settings_change_refused`; nothing changes. One case per key, from the class table (part of `agent_cannot_write_any_safety_key`).
- `base_url_rules`: one case per refusal above, at save and at connection: `ftp://`, `http://user:pw@…`, `?key=`, `#x`, `http://8.8.8.8/v1`, the server's own listeners; a name that resolves to a public address over `http`; a name whose second lookup would answer differently (the server connects to the address it checked); `169.254.169.254`, `0.0.0.0`, `224.0.0.1`; `http://[::ffff:8.8.8.8]`.
- `model_redirect_not_followed`: a `307` to another origin sends nothing there, and the key nowhere.
- `openai_key_bound_to_origin`: after the address changes origin, a recorded request carries no `Authorization` header and the status is `no_api_key`; after a path change on the same origin it carries the key; `model-api-key` is never in an OpenAI-compatible request and `openai-compatible-api-key` never in an Anthropic one.
- `model_keys_never_logged`: with TRACE captured, a turn and a Check connection against a fake endpoint that echoes the key in its error body leave neither key, nor the error body, in any log, activity entry, conversation row or socket frame.

## Required test cases
Every rule above has its own unit test: the server checks in `refab-policy` (M1-09, M1-10) and the gate rules in `refab-gate` (M1-01). In addition, these scenario tests are required (scenario numbers refer to the architecture page's walks). Where a server scenario also needs the API (a job requeued, an approval request created, a running job cancelled), `refab-policy` holds the policy half as `<test name>_policy`, and the API package that owns the rest holds the test under its own name:

| Scenario | Layer | Test |
|---|---|---|
| S3 PETG over the auto-approve bed limit | server | `auto_approve_bed_temp_over_limit_needs_human`: an agent on the PC (e.g. Claude Desktop) auto-approved on a printer with a 70 °C bed limit; a job at 80 °C returns `needs_human` naming the limit; no token is minted; an approval request is created |
| S3 | server | `auto_approve_outside_allowed_hours_needs_human`; `auto_approve_material_not_allowed_needs_human`; `auto_approve_duration_over_limit_needs_human` |
| S7 printer not idle | bridge | `standing_token_printer_not_idle_rejected_retryable`: valid standing token, local opt-in ticked, printer `Busy`/cooling → rejected `printer_not_idle` |
| S7 | server | `rejected_not_idle_requeues_and_retries_with_fresh_command`: the job returns to `queued`; the retry has a new command ID, expiry and token; the old command is never re-sent |
| S7 scan | bridge | `standing_token_gcode_scan_violation_rejected_final`: file contains `M500` → rejected `gcode_scan`; the job fails; the agent and the user are told |
| S7 / ADR-0023 | bridge | `standing_token_without_local_opt_in_rejected`; `standing_token_file_temps_over_token_limits_rejected` |
| S8 runout | bridge | `fault_pause_resume_without_human_token_rejected`: after a runout pause, `job.resume` with a standing token, or none, is rejected; with a human token it passes |
| S8 | server | `fault_resume_never_auto_approved`: under `auto_approve`, a resume after a fault returns `needs_human` |
| S9 reconnect | bridge | `expired_commands_after_reconnect_rejected`; `duplicate_after_reconnect_rejected`; `interrupted_usb_print_is_fault_pause` |
| S9 | server | `queued_jobs_get_fresh_commands_after_reconnect` and are re-checked against the current policy (e.g. limits tightened while offline → `needs_human`) |
| S10 settings by agent | server | `agent_cannot_enable_auto_approve`; `agent_cannot_raise_temp_cap`; `agent_cannot_add_allowed_agent`: each returns `settings_change_refused` with a pointer to the setting in the app or tray; nothing changes; same for the Assistant's grant |
| S11 kill switch | server | `kill_switch_cancels_running_jobs`; `kill_switch_holds_queue`; `kill_switch_turns_off_auto_approve_everywhere_and_clears_ack`; `kill_switch_suspends_agent_write_scopes_keeps_view`; `after_kill_switch_agent_start_refused` |
| S11 | bridge | `after_auto_approve_off_standing_token_rejected` (the server's mode is off in `config.sync`, so a standing token is refused even with the local opt-in ticked) |
| ADR-0037 classes | server | `agent_cannot_write_any_safety_key`: for every key of class `safety` in `configuration.md`'s tables, `update_printer_setup` with it is `settings_change_refused` and stores nothing, and so is the settings route with the Assistant's grant; one test case per key, generated from the class table |
| ADR-0037 classes | server | `every_field_has_one_class` and `no_safety_field_is_agent_owned` (`refab-config`) |
| ADR-0037 set-up | server | `agent_writes_setup_key_with_history_and_reason`: the version names the agent and the reason; nothing is sent to the bridge but the next `config.sync`, whose checked limits are unchanged; `person_undoes_agent_change` |
| ADR-0037 proposals | server | `request_settings_change_places_prefilled_card_and_changes_nothing` (the layer's version is unchanged until the person saves); `secret_never_proposed` (a secret named in `changes` stores no proposal and its value is never stored or logged); `tray_only_field_not_proposed` |
| ADR-0037 auto-approve | server | `auto_approve_needs_person_confirmation_of_agent_set_nozzle_and_material`: an auto-approved agent's start on a printer whose nozzle or loaded material an agent set is `needs_human` (`unconfirmed_setup_value`); after the person confirms it, the start is allowed; under `always_ask` the approval card shows the source |
| P1 design approval | server | `agent_cannot_approve_design_version`: no tool approves; the route answers an agent `403 human_only` (the Assistant's grant too); the socket refuses `approveDesign` and `ApproveDesignButton`; nothing changes |
| P1 | server | `slice_refuses_unapproved_version_and_its_files`; `imported_or_reread_version_is_not_approved` |
| P1 no code | server, worker | `design_document_with_code_refused` (an unknown field, an unknown feature type, a string where a value goes: `design_invalid`, nothing stored); `cad_worker_never_evaluates_document_strings` (P1-08's source check) |
| P1 workers | worker host | `worker_network_blocked`; `worker_gets_no_credential_or_secret` (its environment and inputs) |
| P1 person routes | server | `agent_cannot_set_compute_pin`; `agent_cannot_delete_project_or_edit_note` (`403 human_only`, no tool) |
