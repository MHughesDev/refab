# Architecture decision records

MADR format. One decision per file. Supersede, don't edit, accepted records.

| # | Decision | Status |
|---|---|---|
| 0001 | [Modular monolith with async workers and an edge bridge](0001-modular-monolith-with-workers-and-edge-bridge.md) | Accepted; amended by 0028 |
| 0002 | [Bridge connects to the cloud over an outbound WebSocket](0002-bridge-outbound-websocket.md) | Accepted; amended by 0028 |
| 0003 | [Commands carry an ID and expiry and execute at most once](0003-commands-expire-and-are-idempotent.md) | Accepted |
| 0004 | [Bridge is the source of truth for printer state](0004-bridge-is-source-of-truth-for-printer-state.md) | Accepted |
| 0005 | [Safety is enforced in three layers](0005-three-layer-safety-enforcement.md) | Accepted |
| 0006 | [Slice in the cloud for v1](0006-cloud-slicing-v1.md) | Superseded by 0028 |
| 0007 | [Job lifecycle as an explicit state machine in Postgres](0007-job-lifecycle-state-machine-in-postgres.md) | Accepted; amended by 0028 |
| 0008 | [Managed identity provider with OAuth 2.1 for MCP](0008-managed-identity-with-oauth21-for-mcp.md) | Superseded by 0028 |
| 0009 | [Shared database with per-account isolation](0009-shared-database-tenant-isolation.md) | Superseded by 0028 |
| 0010 | [Layered, versioned configuration with field ownership](0010-layered-versioned-configuration.md) | Accepted |
| 0011 | [One printer driver interface in the bridge](0011-printer-driver-trait.md) | Accepted |
| 0012 | [MCP server is a thin layer inside the main backend](0012-mcp-as-thin-layer.md) | Accepted |
| 0013 | [Dependency licensing policy for a subscription product](0013-dependency-licensing-policy.md) | Accepted; amended by 0028, 0030, 0032 and 0034 |
| 0014 | [Languages: Rust core, Python where needed, TypeScript + React for UIs](0014-languages-rust-core-python-workers-typescript-ui.md) | Accepted; amended by 0031 |
| 0015 | [Approval tokens are signed by the cloud and minted at start time](0015-cloud-signed-approval-tokens-minted-at-start.md) | Accepted; bed-clear clause superseded by 0023; amended by 0028 |
| 0016 | [Command lifetime is bounded, dedupe is persistent, and clock skew blocks physical commands](0016-command-lifetime-bounds-and-persistent-dedupe.md) | Accepted |
| 0017 | [Monorepo tooling: native workspaces and a `just` task file](0017-monorepo-tooling.md) | Accepted |
| 0018 | [Crate layout and module boundaries](0018-crate-layout-and-module-boundaries.md) | Accepted |
| 0019 | [Bridge tray UI: Tauri 2 with React, hosting the bridge core in-process](0019-bridge-ui-tauri.md) | Accepted; amended by 0035 |
| 0020 | [Drivers talk to a transport trait; simulators run in-process](0020-driver-transports-and-in-process-simulators.md) | Accepted |
| 0021 | [Agent-first app: the Refab Assistant and outside agents share one tool layer](0021-agent-first-app-with-shared-tool-layer.md) | Accepted; amended by 0029 and 0038 |
| 0022 | [A2UI v1.0 for the cards in the Assistant chat, with human-only cards outside the agent's reach](0022-a2ui-for-agent-rendered-cards.md) | Accepted |
| 0023 | [Auto-approve: a standing approval that needs both the cloud setting and a local opt-in on the bridge](0023-auto-approve-with-cloud-and-bridge-opt-in.md) | Accepted; amended by 0028; extended by 0047 |
| 0024 | [Use rmcp, the official Rust MCP SDK, for the MCP adapter](0024-rmcp-for-the-mcp-server.md) | Accepted; OAuth part superseded by 0040 |
| 0025 | [Hosting and managed services for v1](0025-hosting-and-managed-services.md) | Superseded by 0028 |
| 0026 | [Allow the PSF-2.0 and Python-2.0 licences](0026-allow-psf-and-python-licences.md) | Accepted |
| 0027 | [Local server mode: the whole server on the control PC](0027-local-server-mode-on-the-control-pc.md) | Superseded by 0028 |
| 0028 | [Local only: one install on the control PC, no cloud, no accounts](0028-local-only-single-install-no-accounts.md) | Accepted; amended by 0030, 0031, 0032, 0038 and 0044 |
| 0029 | [Chat-first app with a minimal UI around the chat](0029-chat-first-app-with-a-minimal-ui.md) | Accepted; amended by 0035 |
| 0030 | [Refab is open source under the MIT licence](0030-open-source-under-mit.md) | Accepted |
| 0031 | [Photos → CAD is a core v1 feature, on the PC](0031-photos-to-cad-is-core-on-the-pc.md) | Accepted |
| 0032 | [Photos → CAD engines: AliceVision, build123d on Open CASCADE, permissive mesh tools](0032-photos-to-cad-engines-and-licences.md) | Accepted; amended by 0034 and 0043; its inbound-rule clause superseded by 0045 |
| 0033 | [Saved projects, and printer profiles detected from the printer](0033-saved-projects-and-detected-printer-profiles.md) | Accepted; amended by 0037 |
| 0034 | [Our own engine pack, and the licences allowed in native libraries](0034-engine-pack-and-native-library-licences.md) | Accepted; extended by 0039 and 0041 |
| 0035 | [The Windows app is the full control centre; the phone stays minimal](0035-windows-app-is-the-full-control-centre.md) | Accepted |
| 0036 | [Releases from GitHub with no servers: the installer, in-app updates and Google Play testing](0036-releases-from-github-with-no-servers.md) | Accepted; amended by 0043 and 0044 |
| 0037 | [The Assistant sets up printers with the person, and each printer keeps a logbook](0037-assistant-sets-up-printers-and-keeps-a-logbook.md) | Accepted |
| 0038 | [The person chooses the Assistant's model: Anthropic, any OpenAI-compatible endpoint, or none](0038-choose-the-assistant-model-provider.md) | Accepted |
| 0039 | [Notice-only licences are allowed for the workers' Python packages too](0039-notice-only-licences-for-worker-python-packages.md) | Accepted |
| 0040 | [The MCP server uses the tray's local grant tokens, not OAuth](0040-mcp-server-uses-local-grant-tokens-not-oauth.md) | Accepted |
| 0041 | [SciPy's bundled licences are allowed in the workers' native files](0041-scipy-bundled-licences-in-the-workers-native-files.md) | Accepted |
| 0042 | [One administrator prompt at install, for the workers' firewall rules](0042-one-administrator-prompt-for-the-workers-firewall-rules.md) | Accepted; extended by 0045 |
| 0043 | [The engine pack and Open CASCADE's source are separate files on each release](0043-engine-pack-and-occt-source-as-release-files.md) | Accepted |
| 0044 | [The data folder is `%LOCALAPPDATA%\Refab Data`, not the install folder](0044-data-folder-beside-the-install-folder.md) | Accepted |
| 0045 | [Network printers: the bridge reaches them on the private local network only, finds them by one-shot mDNS, and keeps their keys](0045-network-printers-on-the-private-lan-only.md) | Accepted |
| 0046 | [The queue routes "best available" when a job is queued, and an approval is bound to one printer](0046-queue-routes-best-available-and-binds-the-approval-to-a-printer.md) | Accepted |
| 0047 | [Auto-approve in M2: how a standing token is minted and checked, how long the acknowledgment lasts, and what ends it](0047-auto-approve-standing-tokens-ack-lifetime-and-bridge-checks.md) | Accepted |
| 0048 | [The server's inbound rule for phones, in the same administrator prompt](0048-server-inbound-rule-for-phones-in-the-same-prompt.md) | Accepted |
| 0049 | [Time zones come from the IANA database built into the server](0049-time-zones-from-the-bundled-iana-database.md) | Accepted |
| 0050 | [Klipper's extended commands and macros are checked by the bridge gate](0050-klipper-extended-commands-in-the-gate.md) | Accepted |
| 0051 | [The phone app ships no Google Play services and no ML Kit](0051-no-google-services-in-the-phone-app.md) | Accepted |
| 0052 | [AliceVision in the engine pack is built with OpenCV, because CCTag needs it](0052-alicevision-built-with-opencv-for-cctag.md) | Accepted |
| 0053 | [An allowed macro's `TARGET` parameters are held to a heater's cap](0053-allowed-macro-target-parameters-checked.md) | Accepted |
| 0054 | [The engine pack's OpenCV includes contrib (for `optflow`), from the vcpkg registry](0054-opencv-contrib-for-alicevision-optflow.md) | Accepted |
| 0055 | [The remote link: paired phones reach the PC from any network, directly, with no relay](0055-remote-link-direct-to-paired-phones.md) | Accepted |
| 0056 | [The phone's remote-link library is reached over plain JNI, not uniffi](0056-phone-link-library-over-plain-jni.md) | Accepted |
| 0057 | [Claude on this PC is connected at install, with no token to copy](0057-claude-on-this-pc-connected-at-install.md) | Accepted |
| 0058 | [One-screen first run: install, scan one code, print](0058-one-screen-first-run.md) | Accepted |
| 0059 | [One agent-access switch: Limited or Full](0059-one-agent-access-switch.md) | Accepted |
| 0060 | [Automatic upkeep and fewer settings](0060-automatic-upkeep-and-fewer-settings.md) | Accepted |
