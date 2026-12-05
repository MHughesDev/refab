# Dependency licensing policy for a subscription product

## Status
Accepted (2026-12-02). Amended by ADR-0028 (everything shipped is distributed), ADR-0030 (MIT) and ADR-0032 (Open CASCADE, the one LGPL library allowed to ship) and ADR-0034 (licences allowed in shipped native code).

## Context and Problem Statement
The product is sold as a subscription; the bridge and app are distributed, the cloud is not. Several useful tools are GPL/AGPL.

## Decision Drivers
- Commercial viability
- Legal risk

## Considered Options
- Permissive-only everywhere
- Policy by location (see docs/licensing.md)
- Ignore licensing until launch

## Decision Outcome
Chosen option: **Policy by location (see docs/licensing.md)**, because it keeps distributed components permissive while allowing proven GPL/AGPL tools server-side under strict rules (unmodified, AGPL as separate processes).

### Consequences
- Good: Use of OrcaSlicer, PyMeshLab, OpenMVS without relicensing our code
- Bad: Re-audit needed before any self-hosted offering; legal review before launch
