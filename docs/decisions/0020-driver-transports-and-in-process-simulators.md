# Drivers talk to a transport trait; simulators run in-process

## Status
Accepted (2026-12-02)

## Context and Problem Statement
Every driver must be tested against a simulated printer (CLAUDE.md; driver spec "Testing"). Virtual COM ports differ by OS, need extra installs on Windows, and make tests flaky. CI runs on Linux and Windows. Tests must be deterministic.

## Decision Drivers
- Deterministic, fast tests on every OS without drivers or ports
- The same driver code runs in tests and in production
- Fault injection: resends, checksum errors, busy, dropped lines, unplugging

## Considered Options
- Drivers own their I/O (serialport, HTTP clients); tests use virtual serial ports and local servers
- Drivers talk to a `Transport` trait; production wraps serialport/HTTP/MQTT; tests plug in an in-process simulator
- Mock the driver trait itself

## Decision Outcome
Chosen option: **a `Transport` trait with in-process simulators**.

- `refab-driver` defines byte-stream transport for serial printers (`AsyncRead + AsyncWrite` with open/close and a disconnect signal), and request-style transports for HTTP/WebSocket/MQTT drivers as they arrive.
- `refab-driver-marlin-usb` uses `serialport` (MPL-2.0) only inside its production transport. Its fake Marlin device implements the same transport in memory and is scripted per test: ok, `Resend:`, `busy:`, `T:` reports, `//action:` lines, checksum errors, silence, unplug.
- Time inside drivers comes from an injected clock, so timeouts are tested with paused time (`tokio::time::pause`), not real sleeps.
- One conformance suite in `refab-driver` runs against every driver's simulator: connect returns capabilities, a short file streams to completion, pause/resume/cancel, emergency stop, disconnect becomes an error state.
- Real-port tests (an actual Ender 3) are a manual checklist, not CI.

### Consequences
- Good: CI needs no hardware and no virtual ports; faults are reproducible.
- Good: Mocking at the transport keeps the real protocol code under test, unlike mocking the trait.
- Bad: A simulator can differ from real firmware. Recorded traces from the real printer are added as fixtures once the hardware checklist runs.
