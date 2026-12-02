# Licensing and dependency policy

The product is sold as a **subscription**. This doc records which licenses are safe where, and the status of each planned dependency. It is a working engineering record, **not legal advice**; get a lawyer's review before launch.

## Where code runs matters
| Location | Distributed to customers? | What that means |
|---|---|---|
| Cloud (`services/api`, `services/workers`) | No, it runs on our servers | GPL code is generally fine to *use* server-side (GPL obligations trigger on distribution). **AGPL is different:** it also covers users interacting with the program over a network, so modified AGPL code we expose would require publishing our changes. |
| Bridge (`apps/bridge`, Windows installer) | **Yes** | Avoid GPL/AGPL entirely. Permissive (MIT, Apache-2.0, BSD) and file-level copyleft (MPL-2.0) are fine. |
| Mobile app (`apps/mobile`, Play Store) | **Yes** | Same as the bridge. |

**If we ever offer a self-hosted or on-premise version, cloud code becomes distributed too.** Re-audit before doing that.

## Policy
1. **Allowed anywhere:** MIT, BSD-2/3, Apache-2.0, ISC, Zlib, MPL-2.0 (keep any changes to MPL files public), Unicode-3.0 and Unicode-DFS-2016 (Unicode data tables), CC0-1.0, Unlicense, PSF-2.0 and Python-2.0 (ADR-0026). This is the list in `.github/license-allowlists/permissive.txt`, which item 6 checks.
2. **Cloud only, used unmodified:** LGPL, GPL.
3. **Cloud only, unmodified, run as a separate process (CLI), with a source/notice link:** AGPL. Never link AGPL code into our services, never modify it without a decision record.
4. **Never:** non-commercial licenses (e.g. CC-BY-NC), "source-available" licenses that forbid competing services, unknown licenses.
5. **Third-party APIs** need written commercial or business terms that allow use inside a paid product.
6. CI checks licenses on every push and PR (`just licenses`, the `licenses` job in `.github/workflows/ci.yml`). The allow-list is `.github/license-allowlists/permissive.txt`: the SPDX ids MIT, Apache-2.0, BSD-2-Clause, BSD-3-Clause, ISC, Zlib, MPL-2.0, Unicode-3.0, Unicode-DFS-2016, CC0-1.0 and Unlicense. Licences are read as SPDX expressions (`A OR B` passes if either side is allowed); anything else, including an unknown licence, fails.
   - **Rust** (whole workspace, bridge and cloud): `cargo-deny` (`cargo deny check licenses bans sources`, config in `deny.toml`). `deny.toml`'s allow-list must equal `permissive.txt`; the check fails if they differ.
   - **npm** (`apps/mobile`, `apps/bridge/ui`, dependencies and dev dependencies): `pnpm licenses list --json`, checked against `permissive.txt` by `.github/license-allowlists/check_licenses.py`.
   - **Python** (`services/workers`): `pip-licenses` over the uv environment, checked by the same script against `permissive.txt`; GPL or LGPL only for a package named in `.github/license-allowlists/workers-copyleft.txt` (item 2); AGPL never as a Python dependency (item 3).

   A new dependency outside the policy needs an ADR.
7. Ship a third-party notices file with the bridge and mobile app.

## Planned dependencies
| Dependency | Use | License | Where | Status |
|---|---|---|---|---|
| React Native, Expo | Mobile app | MIT | App | OK |
| Tauri | Bridge UI shell | MIT / Apache-2.0 | Bridge | OK |
| serialport-rs | USB serial | MPL-2.0 (docs.rs) | Bridge | OK. Publish any changes to its files. |
| MCP Rust SDK (`rmcp`) | MCP server | Verify (official SDKs are MIT/Apache) | Cloud | Verify before adopting |
| axum, tokio, sqlx, serde, schemars | Rust backend | MIT / Apache-2.0 | Cloud + bridge | OK (verify versions) |
| build123d | CAD generation | Apache-2.0 | Cloud | OK |
| CadQuery | CAD (alternative) | Apache-2.0 | Cloud | OK |
| OCP / Open CASCADE (OCCT) | CAD kernel under build123d | LGPL-2.1 + Open CASCADE exception; commercial use allowed without fees | Cloud | OK (dynamically linked via wheels) |
| trimesh | Mesh I/O and measuring | MIT | Cloud | OK |
| Open3D | Alignment, ground removal | MIT | Cloud | OK (verify) |
| PyMeshLab | Mesh cleanup | **GPL** | Cloud only | OK server-side, unmodified. Never ship in bridge/app. |
| pymeshfix / MeshFix | Watertight repair | **GPL (verify)** | Cloud only | Same as PyMeshLab |
| fast-simplification | Decimation | MIT (verify) | Cloud | OK |
| COLMAP | Photogrammetry (later) | BSD, but some bundled parts are GPL/AGPL depending on build options | Cloud only | Build without the copyleft parts, or treat as AGPL-tool rules |
| OpenMVS | Dense mesh (later) | **AGPL** | Cloud only | AGPL rules: unmodified CLI, separate process, source link |
| OrcaSlicer | Slicing | **AGPL-3.0** (same family as PrusaSlicer, which is AGPL-3.0) | Cloud; in local mode only the user's own install | AGPL rules. Profiles are data; check their license before redistributing. In local server mode (ADR-0027) Refab calls a slicer the user installed themselves, unmodified, through its command line, and never bundles or downloads it for them. |
| PostgreSQL | Local server mode database (ADR-0027) | PostgreSQL License (permissive) | Bundled in the Windows installer | Allowed. Check every library bundled with the Windows binaries against this policy before shipping. |
| OctoPrint, Moonraker, PrusaLink, Bambu firmware | Printers we talk to | Various | Not bundled | We only call their network APIs: no license obligation. Don't bundle their code. |
| Kiln, Obico | Reference only | AGPL | — | **Do not copy code.** Study behavior and docs only. |
| cadrille, CADReasoner (scan-to-CAD models) | Possible helpers | Unknown | Cloud | **Check code and model-weight licenses before use**; research weights are often non-commercial. |
| KIRI Engine API | Photos → mesh | Commercial API, pay-as-you-go | Cloud | **Get their business/API terms in writing**; confirm use inside a paid subscription product is allowed. |
| Anthropic / other LLM APIs | CAD agent | Commercial terms | Cloud | Review commercial terms; pass usage costs into credits. |

## Trademarks
Use brand names (Prusa, Bambu Lab, Creality, OctoPrint, Klipper) only to describe compatibility ("works with…"). Don't use them in the product name, logo or ads in a way that suggests endorsement.
