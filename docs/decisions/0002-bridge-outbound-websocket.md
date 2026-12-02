# Bridge connects to the cloud over an outbound WebSocket

## Status
Accepted (2026-12-02)

## Context and Problem Statement
Bridges sit behind home routers; the cloud must deliver commands and receive telemetry without port forwarding.

## Decision Drivers
- D3 security (no inbound exposure)
- D2 outage tolerance
- D5 simplicity

## Considered Options
- Outbound WebSocket to our Device Hub
- Managed MQTT broker
- VPN / tunnel to printer UIs
- Polling

## Decision Outcome
Chosen option: **Outbound WebSocket to our Device Hub**, because it needs no extra vendor, works through home NAT, and lets us define acknowledgements and expiry exactly as the safety model needs. MQTT remains a fallback option if connection management becomes a burden.

### Consequences
- Good: Printers never exposed
- Good: Full control over message semantics
- Bad: We implement presence, reconnect and backpressure ourselves
