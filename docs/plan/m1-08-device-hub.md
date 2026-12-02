# M1-08 · Device Hub

**Milestone:** M1 · **Status:** planned · **Depends on:** [M1-07](m1-07-server-foundation-sqlite-printers-settings-files.md)

## Goal
The server end of the bridge protocol, on 127.0.0.1 (ADR-0028): pairing codes (handed to the bridge by the tray, no typing) and device binding, challenge auth, one session per bridge, presence, the dispatcher (stamp, send once, ack, not delivered), event ingest with dedupe, heartbeat with server_time, and snapshot reconciliation into the shadow state.

## Owns (may create and change)
- services/api/src/hub/**
- services/api/migrations (hub tables only)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- Other services/api modules (call their public functions only)

## Implements
- [bridge-hub-protocol › Authentication and pairing](../specs/bridge-hub-protocol.md)
- [bridge-hub-protocol › Delivery rules (ADR-0003)](../specs/bridge-hub-protocol.md)
- [bridge-hub-protocol › Connection lifecycle](../specs/bridge-hub-protocol.md)
- [bridge-hub-protocol › Message types (v0)](../specs/bridge-hub-protocol.md)

## Decisions it follows
- [ADR-0002](../decisions/0002-bridge-outbound-websocket.md)
- [ADR-0003](../decisions/0003-commands-expire-and-are-idempotent.md)
- [ADR-0004](../decisions/0004-bridge-is-source-of-truth-for-printer-state.md)
- [ADR-0015](../decisions/0015-cloud-signed-approval-tokens-minted-at-start.md)
- [ADR-0016](../decisions/0016-command-lifetime-bounds-and-persistent-dedupe.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] With a fake bridge client: `pairing_code_8_chars_valid_10_min`, `pairing_code_single_use`, `pair_returns_device_id_and_token_keys`
- [ ] `connect_requires_valid_challenge_signature`; `revoked_device_closed_and_refused`; `session_bound_to_device`; `hub_listens_on_loopback_only`
- [ ] `offline_after_60s_silence` (paused time); `pong_carries_server_time`
- [ ] `dispatcher_stamps_ulid_and_expiry_at_most_10_min`; `sent_once_never_resent_after_reconnect`; `no_live_session_not_queued`; `no_ack_by_expiry_marks_not_delivered`
- [ ] `events_deduplicated_by_id`; `snapshot_replaces_shadow`; `ack_statuses_reach_jobs`
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- docs/architecture/page/arch.json: the parts it builds move to `p` or `b`; rebuild the page

## Architecture parts it builds
`pairing`, `sessions`, `dispatcher`, `disp-stamp`, `disp-send`, `disp-ack`, `disp-expire`, `ingest`, `heartbeat`, `fanout`
