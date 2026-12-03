# Time zones come from the IANA database built into the server

## Status
Accepted (2026-12-03), work package G-02, by the orchestrator under the owner's standing approval.

## Context and Problem Statement
Quiet hours, a printer's start schedule and auto-approve's allowed hours are local times in the install's `time_zone`, an IANA name such as `Europe/London` (`configuration.md`). The policy engine is pure (ADR-0018): it takes the zone's UTC offset at `now` from its caller and reads no clock or database. Until G-02 the caller knew only `UTC` and `Etc/GMT±N`, so on a PC in any other zone every start inside a schedule or quiet hours was refused and allowed hours never held (`time_zone_unknown`, failing closed). The caller needs the offset of every IANA zone at a given instant, daylight saving included.

## Decision Drivers
- Safety: the same instant must give the same local time on the PC and in CI, and an unknown name must stay unknown (fail closed), never fall back to UTC.
- Licences (`docs/licensing.md`, ADR-0030): permissive only, pinned.
- The server's logic must be testable on Linux (Windows-only code cannot be built in CI's Linux jobs).
- `time_zone` holds an IANA name, which Windows does not use natively.

## Considered Options
1. **jiff with its bundled IANA tzdb** (`jiff` 1.1.0, `default-features = false`, features `std` and `tzdb-bundle-always`; the data in `jiff-tzdb` 1.0.0).
2. **The Windows time-zone API** (`GetDynamicTimeZoneInformation`, `SystemTimeToTzSpecificLocalTimeEx`), with the IANA name mapped to a Windows zone through CLDR's `windowsZones` table.
3. **The host's zoneinfo** (`/usr/share/zoneinfo`) where it exists, the bundled database on Windows (jiff's default).

## Decision Outcome
Chosen: option 1. `services/api/src/jobs/facts.rs` works out the offset with `jiff::tz::TimeZone::get(name)` at the instant asked, and hands the policy the result; a name the database does not know gives `None`, which the policy refuses as `time_zone_unknown`.
- Option 2 would need its own mapping table (and a second name space to keep in sync), only works on Windows, so the conversion could not be tested in the Linux CI jobs, and Windows' rules for a zone can differ from IANA's for past dates.
- Option 3 would read different rules on a developer's Linux machine than on the PC; `tzdb-bundle-always` keeps one set everywhere.
- Licences: `jiff`, `jiff-core`, `jiff-static`, `jiff-tzdb` and `jiff-tzdb-platform` are `Unlicense OR MIT`; the IANA tz data they embed is in the public domain. All are on the allow-list. `jiff` 1.1.0 was already in the lockfile through `rmcp`.

### Consequences
- Good: every IANA zone works, daylight-saving changes included, the same on the PC and in tests; unknown names still fail closed.
- Good: no Windows-only code path, so the conversion is covered by Linux tests.
- Bad: the rules are as fresh as the `jiff-tzdb` version in the build (IANA 2026f at 1.0.0). A government's rule change reaches an install only with a Refab update, so keep `jiff-tzdb` current when releasing. A stale rule shifts local time by the change (usually an hour) for that zone only.
- Neutral: about 200 KB of zone data in `refab-api.exe`.

## More Information
- `services/api/src/jobs/facts.rs` (`utc_offset_s`, `install_facts_at`, and the tests `allowed_hours_in_europe_london_across_the_dst_change`, `allowed_hours_in_america_los_angeles`, `unknown_zone_still_fails_closed`).
- `docs/specs/configuration.md` (`time_zone`), `docs/specs/safety-policy.md` ("What each check covers").
