# An allowed macro's `TARGET` parameters are held to a heater's cap

## Status
Accepted (2026-12-03), by the orchestrator under the owner's standing approval. Amends ADR-0050 point 4 (which parameters of a macro allowed by name are checked); everything else in ADR-0050 stands.

## Context and Problem Statement
ADR-0050 checks a macro the person allowed by name (`safety.allowed_macros`) only on parameters whose key contains `TEMP`, `EXTRUDER`, `HOTEND`, `NOZZLE`, `BED` or `CHAMBER`. Klipper macros commonly take a heater and a target the way Klipper's own heater commands do (`PREHEAT HEATER=extruder TARGET=300`, `HEAT_SOAK TARGET=110`), and `TARGET` matches none of those words, so a job file or a raw line could pass any temperature through such a macro. The bridge's caps must hold even when the server is wrong (CLAUDE.md rule 3), and the person who allows a macro by name is choosing what it does, not lifting the caps.

## Decision Drivers
- Safety rule 3: temperature caps are the bridge's own, local limit.
- Keep a common Klipper set-up (`START_PRINT`, preheat macros) usable once the person allows it.
- One readable rule, like ADR-0050's.

## Considered Options
1. **Read `TARGET` as a temperature:** a parameter whose key contains `TARGET` and none of ADR-0050's heater words is checked against the cap of the heater each `HEATER=` names (`extruder…` the nozzle, `heater_bed` the bed, any other refused above 0), or against the nozzle cap when the line names no heater.
2. **Check `TARGET` against every cap** (the lowest wins): refuses an ordinary nozzle preheat whenever the bed cap is lower, which is almost always.
3. **Leave it** as the person's choice when they allow the macro.

## Decision Outcome
Option 1. It reads the line the way Klipper's own `SET_HEATER_TEMPERATURE` is read, keeps preheat macros usable, and holds an unnamed target to the nozzle cap. A value that is a name (`TARGET=extruder`) is not a temperature, as in ADR-0050; one that looks like a number but is not a plain decimal is refused.

### Consequences
- **Good:** a target passed to an allowed macro can no longer exceed the person's caps or heat a chamber.
- **Bad:** a macro that takes a bed target without naming `HEATER=heater_bed` (`HEAT_SOAK TARGET=110`) is held to the nozzle cap, not the bed cap. The macro can name the parameter `BED_TARGET` (checked against the bed cap) or take `HEATER=heater_bed`; what the macro's body does stays outside what the bridge can see (ADR-0050).
