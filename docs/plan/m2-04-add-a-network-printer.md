# M2-04 · Add a network printer: discovery, probe, the key as a bridge secret, identity, Add printer on the phone and PC

**Milestone:** M2 · **Status:** planned · **Depends on:** M2-01 (ADR-0045, printers-api.md and bridge-hub-protocol.md "Network printers (M2)"), M2-02 (moonraker), M2-03 (octoprint)

## Goal
Make Klipper (Moonraker) and OctoPrint printers addable and drivable, safely, as ADR-0045 and the M2 sections of the specs say:
- The bridge core registers both drivers; one address check (private ranges only, own lookup, connect only to the checked address, no redirects, no proxy, never the server's own listeners) used by both drivers and by discovery.
- `discovery.scan` gains one-shot mDNS from an ephemeral UDP port (never binds 5353, never listens, no subnet sweep); `discovery.probe` for an address the person typed (read-only identification).
- Adding: the add check with the key, a recent probe required, nothing stored when the check fails. The key (Moonraker's optional API key, OctoPrint's API key) is the printer's access code: entered only in human-only UI (tray window or paired phone), sent once to the bridge, held with DPAPI, never logged, never returned, never seen by an agent; deleted on a failed add and on remove. `PUT /v1/printers/{id}/access-code`, `POST /v1/printers/probe`, `POST /v1/printers/{id}/connection`, `POST /v1/printers/{id}/identity/confirm` on the server.
- Identity: Moonraker matched again by its identity after DHCP; OctoPrint held under `identity_check` when what it reports changes, until a person confirms. An address change is a person's tap.
- The caps rule: a reported maximum only lowers a cap the person set.
- `interrupted_at`: if M2-06 has already merged its interruption record, use it; else add only what network connection changes need, in its own module.
- Add printer on the phone and in the window: network results, typed address, the key field (secure input), confirm the detected facts and caps.
- Move `connection.tls` from configuration.md "Keys M2 adds" into the class tables with the field in refab-config.

## Owns (may create and change)
- apps/bridge/crates/core/**, apps/bridge/crates/drivers/** (only wiring and fixes found while wiring), packages/protocol/** (run `just schema`), packages/config-schema/**
- services/api/src/fleet/**, services/api/src/hub/**, services/api/src/http/mod.rs (route lines), services/api/src/tools/** (only to keep addresses and keys out of every tool)
- apps/mobile/src/**, apps/mobile/test/**, apps/bridge/ui/**, apps/bridge/src-tauri/** (the secure key field only), packages/client/**
- The network parts of docs/specs (as built); printer-driver-interface.md wiring notes

## Must not touch
- The gate's auto-approve rules (M2-06) and routing (M2-05)
- Accepted ADRs (supersede only)
- No agent path takes an address or a key (rule 5, rule 6)

## Done when (proof)
- [ ] server: `network_address_rules`, `probe_route_is_human_only`, `no_tool_takes_an_address_or_a_key`, `network_add_needs_a_recent_probe`, `network_add_stores_nothing_when_check_fails`, `access_code_never_stored_logged_or_returned`, `access_code_route_is_human_only`, `agent_adds_only_checked_keyless_network_entry`, `octoprint_changed_reports_hold_printer_for_identity_check`, `address_change_is_a_persons_tap`, `detected_max_only_lowers_a_cap`
- [ ] bridge: `network_address_refused_unless_private`, `name_resolving_outside_private_ranges_refused`, `connects_only_to_the_checked_address`, `redirect_never_followed`, `mdns_scan_binds_no_listening_socket`, `no_subnet_sweep`, `different_moonraker_at_address_not_driven`, `access_code_never_in_bridge_logs`, `key_deleted_on_failed_add_and_on_remove`
- [ ] window: `network_key_never_reaches_the_web_view`; phone tests for Add printer with a network result and a typed address
- [ ] An e2e test: add a fake Moonraker printer with a key, print a small file through the full approval path, Stop it
- [ ] `just check` passes; no new warnings
