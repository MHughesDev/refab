# Licensing and dependency policy

Refab is open source under the **MIT licence** (`LICENSE`, ADR-0030). This doc records which licences are safe for the dependencies we ship, and the status of each planned dependency. The rules below keep everything we ship compatible with distributing Refab under MIT. It is a working engineering record, **not legal advice**; get a lawyer's review before launch.

## Where code runs matters
Refab is local only (ADR-0028). Everything we ship runs on the user's own devices, so **everything we ship is distributed**:

| What we ship | Where it runs | Distributed? |
|---|---|---|
| Windows install: the tray app and bridge (`apps/bridge`) and the server (`services/api`) | The user's PC | **Yes** |
| Mobile app (`apps/mobile`, Play Store) | The user's phone | **Yes** |

So the rules are the same everywhere: nothing GPL, LGPL or AGPL in anything we ship, server included. Permissive licences (MIT, Apache-2.0, BSD) and file-level copyleft (MPL-2.0) are fine. The earlier exceptions for code that only ran on our own servers no longer apply: there are no Refab servers.

Software the user installed themselves is not ours to ship. Refab may call a slicer the user installed (OrcaSlicer or PrusaSlicer), unmodified, as a separate process, through its command line. Refab never bundles it, downloads it or links to its code.

## Policy
1. **Allowed anywhere:** MIT, BSD-2/3, Apache-2.0, ISC, Zlib, MPL-2.0 (keep any changes to MPL files public), Unicode-3.0 and Unicode-DFS-2016 (Unicode data tables), CC0-1.0, Unlicense, PSF-2.0 and Python-2.0 (ADR-0026). This is the list in `.github/license-allowlists/permissive.txt`, which item 6 checks. Public-domain code (SQLite) is allowed too.
2. **Never shipped:** LGPL, GPL. Not in the Windows install and not in the app.
3. **Never shipped, never linked:** AGPL. The only AGPL software Refab touches is a slicer the user installed themselves, called unmodified through its command line as a separate process (see above). Refab never modifies, bundles or downloads it.
4. **Never:** non-commercial licences (e.g. CC-BY-NC), "source-available" licences that forbid competing services, unknown licences.
5. **Third-party APIs** need written terms that allow this use, including any later paid offering. This includes the model API the Assistant calls with the user's own key.
6. CI checks licences on every push and PR (`just licenses`, the `licenses` job in `.github/workflows/ci.yml`). The allow-list is `.github/license-allowlists/permissive.txt`: the SPDX ids MIT, Apache-2.0, BSD-2-Clause, BSD-3-Clause, ISC, Zlib, MPL-2.0, Unicode-3.0, Unicode-DFS-2016, CC0-1.0 and Unlicense. Licences are read as SPDX expressions (`A OR B` passes if either side is allowed); anything else, including an unknown licence, fails.
   - **Rust** (whole workspace: the bridge and the server): `cargo-deny` (`cargo deny check licenses bans sources`, config in `deny.toml`). `deny.toml`'s allow-list must equal `permissive.txt`; the check fails if they differ.
   - **npm** (`apps/mobile`, `apps/bridge/ui`, dependencies and dev dependencies): `pnpm licenses list --json`, checked against `permissive.txt` by `.github/license-allowlists/check_licenses.py`.
     - **Build-only tools.** Expo and React Native depend on build tools: Metro, Babel, the Expo CLI and its config plugins. These run on the developer's machine or in CI and never ship in the app. A few of them carry a licence outside `permissive.txt`. Such a package is allowed only by name, in `.github/license-allowlists/npm-build-only.txt`. Each line gives the package, its licence, and why it is build-only. The listed package may carry only that licence. The list may name only BlueOak-1.0.0, CC-BY-4.0, 0BSD, Unlicense or Python-2.0, never GPL, LGPL, AGPL or an unknown licence. A package goes on the list only after a check that Metro does not bundle it: `pnpm --filter @refab/mobile bundle-modules` lists every module in the app's JS bundle and fails if a listed package is in it. A build-only package that turns out to ship needs an ADR.
   - **Python** (`services/workers`): `pip-licenses` over the uv environment, checked by the same script against `permissive.txt`; GPL or LGPL only for a package named in `.github/license-allowlists/workers-copyleft.txt`; AGPL never. The Python workers are not shipped in v1 (ADR-0028). Before any of them ships, every package in `workers-copyleft.txt` has to go: nothing GPL or LGPL may ship (item 2).

   A new dependency outside the policy needs an ADR.
7. Ship a third-party notices file with the Windows install and the mobile app.

## Planned dependencies
| Dependency | Use | License | Where | Status |
|---|---|---|---|---|
| React Native, Expo | Mobile app | MIT | App | OK |
| Tauri | Tray app shell | MIT / Apache-2.0 | Windows install | OK |
| serialport-rs | USB serial | MPL-2.0 (docs.rs) | Bridge | OK. Publish any changes to its files. |
| MCP Rust SDK (`rmcp`) | Local MCP server | Verify (official SDKs are MIT/Apache) | Server | Verify before adopting |
| axum, tokio, sqlx, serde, schemars | Rust core | MIT / Apache-2.0 | Server + bridge | OK (verify versions) |
| SQLite | The server's database (ADR-0028) | Public domain | Server | Allowed. Its Rust bindings (e.g. sqlx's SQLite driver, `libsqlite3-sys`) are checked against this policy by the package that adds them. |
| OrcaSlicer | Slicing | **AGPL-3.0** | Only the user's own install; never bundled or downloaded by us | Called unmodified through its command line, as a separate process. Profiles are data; check their licence before shipping any. Legal check before launch that calling it does not make Refab a distributor. |
| PrusaSlicer | Slicing | **AGPL-3.0** | Only the user's own install; never bundled or downloaded by us | Same as OrcaSlicer. |
| build123d, CadQuery | CAD generation | Apache-2.0 | Not in v1 (Photos → CAD) | Out of v1 (ADR-0028). Re-check before use. |
| OCP / Open CASCADE (OCCT) | CAD kernel under build123d | LGPL-2.1 + Open CASCADE exception | Not in v1 (Photos → CAD) | Out of v1. LGPL may not ship (item 2): needs an ADR before any use. |
| trimesh, Open3D, fast-simplification | Mesh I/O, alignment, decimation | MIT (verify) | Not in v1 (Photos → CAD) | Out of v1. Re-check before use. |
| PyMeshLab, pymeshfix / MeshFix | Mesh cleanup, watertight repair | **GPL** | Not in v1 (Photos → CAD) | Out of v1. GPL may not ship (item 2). |
| COLMAP, OpenMVS | Photogrammetry, dense mesh | BSD with GPL/AGPL parts; **AGPL** | Not in v1 (Photos → CAD) | Out of v1. May not ship (items 2 and 3). |
| cadrille, CADReasoner (scan-to-CAD models) | Possible helpers | Unknown | Not in v1 (Photos → CAD) | Out of v1. Check code and model-weight licences before any use; research weights are often non-commercial. |
| KIRI Engine API | Photos → mesh | Commercial API, pay-as-you-go | Not in v1 (Photos → CAD) | Out of v1. Get business/API terms in writing before any use. |
| OctoPrint, Moonraker, PrusaLink, Bambu firmware | Printers we talk to | Various | Not bundled | We only call their network APIs: no license obligation. Don't bundle their code. |
| Kiln, Obico | Reference only | AGPL | — | **Do not copy code.** Study behavior and docs only. |
| Anthropic API | The Refab Assistant, on the user's own key | Commercial terms | Called from the server on the PC | Review the commercial terms for use inside a paid product, with the user's own key. |

## Trademarks
Use brand names (Prusa, Bambu Lab, Creality, OctoPrint, Klipper) only to describe compatibility ("works with…"). Don't use them in the product name, logo or ads in a way that suggests endorsement.
