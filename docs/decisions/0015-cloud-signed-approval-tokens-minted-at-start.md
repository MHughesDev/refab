# Approval tokens are signed by the cloud and minted at start time

## Status
Accepted (2026-12-02). The clause "an auto-approve rule never supplies a bed-clear confirmation" is superseded by ADR-0023 (standing acknowledgment plus local bridge opt-in).

## Context and Problem Statement
The safety policy says an approval produces a "signed approval token" that `job.start` carries and the bridge checks, but it did not say who signs it, how the bridge verifies it, how long it lives, or how it relates to the bed-clear confirmation. Two cases break a naive "mint at approval" design:
- A job approved now may wait in `queued` behind a long print. A token minted at approval would either expire or need a long life, and the bed state it vouched for is stale.
- `auto_approve_within_limits` cannot confirm that a bed is clear: only a person looking at the printer can.

## Decision Drivers
- D1 physical safety: the bridge must be able to verify, on its own, that a person (or a rule the person set) approved this exact job on this exact printer, and that someone confirmed the bed is clear when the printer requires it
- D3 security: a compromised bridge must not be able to mint approvals for other bridges
- D2 outage tolerance: verification needs no call back to the cloud

## Considered Options
- Cloud-signed token (Ed25519), bridge verifies with a public key pinned at pairing; minted when the job is about to start
- Per-device shared secret (HMAC) minted at approval time
- Phone-signed approvals (each phone holds a key)

## Decision Outcome
Chosen option: **cloud-signed Ed25519 token, minted at start time**, because the bridge needs only a public key (a leaked bridge cannot forge tokens), it verifies offline, and the same token shape can later carry a phone signature (v2, ADR-0005).

- **Approval and token are two steps.** Approving a job (by the user, or by an auto-approve rule) moves it towards `queued`. The token is minted only when the job is about to start: the file is in the bridge's cache with a matching hash, the printer is idle, and, if the printer requires it, the user has just confirmed in the app that the bed is clear.
- **Bed-clear is always a person.** An auto-approve rule never supplies a bed-clear confirmation. If the printer requires one, the job waits in `awaiting_bed_clear` and the user is asked.
- **Claims** (defined in `packages/protocol`): `token_id`, `account_id`, `device_id`, `printer_id`, `job_id`, `gcode_sha256`, `approved_by` (user id or rule id), `bed_clear` (`{by_user, at}` or absent), `issued_at`, `expires_at` (at most 10 minutes after `issued_at`).
- **Signature:** Ed25519 over the canonical encoding defined in `packages/protocol`. The private key lives in the cloud secrets manager. The public key set is delivered at pairing and pinned in the bridge. Rotation sends a new key set signed by a currently pinned key.
- **Bridge checks:** signature valid against a pinned key, every bound field matches the command and the prepared job, not expired, `token_id` not used before, and `bed_clear` present if the printer's local safety settings require it. Each token starts at most one print.

### Consequences
- Good: The bridge can prove an approval with no network round-trip, and a stolen bridge key cannot approve anything.
- Good: Queued jobs no longer depend on a long-lived token. Bed-clear is confirmed when it matters.
- Bad: An unattended queue stops at `awaiting_bed_clear` for printers that require bed-clear. That is intended: the user can turn that setting off per printer.
- Bad: Key rotation and the canonical encoding must be specified and tested carefully.
