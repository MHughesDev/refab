# P1-02 · Photos → CAD licence audit and GPU research

**Milestone:** P1 · **Status:** planned · **Depends on:** nothing

## Goal
Find out, with sources, what ADR-0032 needs before anything ships: what the official AliceVision Windows release bundles and under which licences; whether NVIDIA's CUDA runtime libraries it uses may be redistributed; MeshroomCL's licence, state and quality for AMD/Intel; what the cadquery-ocp and build123d wheels contain and how pip-licenses reports them; the Windows embeddable CPython; trimesh, manifold3d, Open3D and their native dependencies; and how to detect GPUs and CUDA capability on Windows (DXGI, NVML) from Rust.

## Owns (may create and change)
- docs/research/photos-to-cad-licences.md (new)
- docs/research/gpu-tiers.md (new)
- docs/licensing.md ("Planned dependencies" rows for P1 only, with the findings)

## Must not touch
- Any path not listed under "Owns" (ask the orchestrator instead)
- Accepted ADRs (supersede, never edit)
- apps/mobile/** and apps/bridge/** unless listed (M1-21 and the tray are in flight)
- Safety settings, approval or permission code paths (CLAUDE.md rules 1-6)
- All code
- docs/specs/** (P1-01)
- docs/decisions/** (report anything that needs a new ADR)

## Implements
- [licensing](../licensing.md)
- [roadmap › P1 — Photos → CAD (in parallel with M1; ADR-0031, ADR-0032)](../roadmap.md)

## Decisions it follows
- [ADR-0013](../decisions/0013-dependency-licensing-policy.md)
- [ADR-0026](../decisions/0026-allow-psf-and-python-licences.md)
- [ADR-0030](../decisions/0030-open-source-under-mit.md)
- [ADR-0031](../decisions/0031-photos-to-cad-is-core-on-the-pc.md)
- [ADR-0032](../decisions/0032-photos-to-cad-engines-and-licences.md)

## Done when (proof)
Every item is a test or command that must pass, run by the orchestrator on review.
- [ ] every claim in both research docs cites a source (URL and date read)
- [ ] photos-to-cad-licences.md has one table row per library in the AliceVision Windows release, with its licence and a verdict (OK, not allowed, needs our own build)
- [ ] a clear recommendation: ship the official AliceVision release, or build our own engine pack (and from what)
- [ ] gpu-tiers.md says how the server detects each tier on Windows, with the crates or APIs and their licences
- [ ] `just check` passes; no new warnings
- [ ] Licences: every new dependency is in the allow-list for where it runs (docs/licensing.md); nothing GPL/AGPL in `apps/`; no code copied from Kiln, Obico or OctoPrint

## Docs to update in the same change
- docs/licensing.md "Planned dependencies"
- (no architecture parts)

## Notes
- Do not download multi-gigabyte files whole: the disk allowance is small. Read release asset lists through the GitHub API, and list a zip's contents by reading its central directory with HTTP range requests where needed.
- This is research, not legal advice; say where a lawyer should look (M4 legal review).
