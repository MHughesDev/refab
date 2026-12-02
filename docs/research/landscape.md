# Landscape (Dec 2026)

## Remote printer control + AI agents (direct competitors on control)
- **SimplyPrint** — cloud fleet platform with a hosted MCP server (~70 tools, OAuth), REST API, webhooks, cloud slicer, broad printer support via its client. Full API write access on higher tiers.
- **Kiln** — open-source (AGPL) MCP server for 3D printing with a hosted endpoint; design (OpenSCAD), slicing, printability checks, mesh repair, printing, monitoring. No photogrammetry.
- **OctoEverywhere / Obico** — remote access + AI failure detection for OctoPrint/Klipper; Obico is open source (AGPL) and self-hostable.
- **Printago** — cloud slicing and fleet routing with a LAN bridge (Fuse) for Windows/macOS/Docker.

## Photo / scan → CAD
- **Backflip AI** — commercial scan-to-CAD and multi-shot Photo-to-CAD (3–6 photos + one known dimension), web app and Fusion add-in.
- **ScanRuler (CNC Kitchen)** — free scan measurement + agent-driven reverse engineering; RE workspace not yet open source.
- **Reverse3D-tool** — early open-source photos/scans → CadQuery via MCP (COLMAP + primitive fitting).
- Research: CAD-Recode, cadrille, CADReasoner (point clouds / images → CadQuery code).

## Photogrammetry APIs
- **KIRI Engine API** — photogrammetry up to 200 photos per upload, 3–5 min processing, pay-as-you-go.
- **Autodesk Reality Capture API** — up to 300 handheld images per job.
- Desktop: RealityScan (free < $1M revenue, Windows), COLMAP + OpenMVS, Meshroom.

## Our differentiation
Photos → measured model → editable CAD → printed and fit-tested part, run end to end by any AI agent, with user approval and per-printer learning. Remote control is table stakes.
