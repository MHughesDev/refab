# Allow the PSF-2.0 and Python-2.0 licences

## Status
Accepted (2026-12-02)

## Context and Problem Statement
`docs/licensing.md` item 1 lists the licences allowed anywhere, and the `just licenses` check (M0-02) enforces it. The protocol models for the workers (M0-03) need `pydantic`, which depends on `typing-extensions`, licensed PSF-2.0 (the Python Software Foundation License). Python's standard backports and several common packages use PSF-2.0 or Python-2.0. Neither is on the list, so the check fails. Item 6 says a licence outside the list needs an ADR first.

## Decision Drivers
- Keep the policy explicit: every allowed licence is named, and the check enforces the names.
- Nothing copyleft in distributed code (ADR-0013).
- Don't fork or vendor around a permissive licence.

## Considered Options
- Add PSF-2.0 and Python-2.0 to the licences allowed anywhere
- Allow them only for `services/workers`
- Replace pydantic with something whose dependencies are all on the current list

## Decision Outcome
Chosen option: **add PSF-2.0 and Python-2.0 to the licences allowed anywhere.** Both are permissive, OSI-approved licences with no copyleft and no field-of-use limits: they require keeping the copyright notice and licence text, as MIT and BSD do. Allowing them only in the workers would make the list depend on where code runs for no safety or legal reason. Replacing pydantic would cost more than it saves.

`.github/license-allowlists/permissive.txt`, `deny.toml` and `docs/licensing.md` item 1 list them. Not: anything GPL, LGPL or AGPL, which this ADR does not touch.

### Consequences
- Good: `pydantic` and similar Python packages pass the check unchanged.
- Good: the policy stays one list, enforced in CI.
- Bad: one more notice to carry in the attribution file when a shipped component uses such a package.
