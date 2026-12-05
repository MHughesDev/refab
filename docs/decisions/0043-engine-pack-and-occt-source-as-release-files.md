# The engine pack and Open CASCADE's source are separate files on each release

## Status
Accepted (2026-12-03). The owner gave the orchestrator authority for decisions like this one. Amends ADR-0032 (the installer no longer offers the engine pack: the tray adds it) and ADR-0036 (what a release holds: the whole engine pack, not only its CUDA part, is a separate file on the release; Open CASCADE's source is a file on the release). ADR-0034's build of the pack and of the OCP wheel is unchanged.

## Context and Problem Statement
Three records describe how the photogrammetry engine pack (our own CI build of AliceVision, ADR-0034) reaches a PC, and they do not agree with each other or with what is built:
- ADR-0032 and `worker-protocol.md`: "the installer offers it, and the tray can add it later".
- ADR-0036 and `releases.md`: the installer contains "the worker runtime and engine pack as P1 adds them"; if the CUDA part is too large for one installer, that part becomes a separate file on the release, fetched by the app only when an NVIDIA GPU is detected and the person agrees, checked against a SHA-256 built into the app.
- In fact no release step builds, fetches or ships the pack. `.github/workflows/engine-pack.yml` builds it and keeps it as a 30-day artifact; `tauri.conf.json` bundles only the workers folder; the notices say the pack is "added separately".

The pack holds AliceVision's programs, the libraries they import and NVIDIA's CUDA runtime libraries (cuBLAS, cuFFT, NPP and others), so it is large: likely more than a gigabyte. The CPU tier needs the same pack (its `draft` pipeline runs AliceVision's programs too), so the pack cannot be split into "NVIDIA only" and "nothing".

The same question applies to Open CASCADE's source. ADR-0032 lets Open CASCADE (LGPL-2.1 with its exception) ship if "where to get the exact source" ships with the install. Today the notices point at the upstream repository's tag and say Refab gives the source on request. The LGPL 2.1 (section 6) is better met by offering equivalent access to the exact source from the same place as the program.

## Decision Drivers
- Installs and updates stay small and quick. The Tauri updater downloads the whole installer on every update; a pack inside it would be downloaded again by every update, by people who never scan.
- No administrator prompt to add the pack (ADR-0042's firewall rules already cover its programs in `<install>\engines\alicevision\bin\`).
- People can check that the file came from this repository's CI, unchanged (ADR-0036), and the app checks it before it runs anything from it.
- Nothing to host (ADR-0036): GitHub Releases only; each file under 2 GiB.
- Open CASCADE's exact source sits beside the program it was built into.

## Considered Options
1. **The engine pack is a separate file on each release; the tray downloads and installs it on a person's request, checked against a SHA-256 built into the app** (chosen).
2. The pack inside the installer: every install and every update carries it, and a release may exceed GitHub's 2 GiB limit per file.
3. The installer offers it as an optional component and downloads it: Tauri's NSIS installer has no components page; the download would need an NSIS download plug-in, and the update path still replaces the installer without the pack.
4. Two installers, with and without the pack: two files to choose between, and the same update problem.

For the source: (a) **the exact source tarball as a file on each release** (chosen); (b) the upstream tag and "on request", as today.

## Decision Outcome
Chosen: option 1, and (a).

**The engine pack file.**
- Each release carries `Refab_X.Y.Z_engine-pack.zip`: the newest unexpired artifact of `engine-pack.yml`'s engine pack job from a run on `main` of this repository, fetched by the release workflow with the job's token (as the OCP wheel is, `releases.md`), checked (`engine.json` says `build: refab`, its licence list has no problems, every program it holds is one the firewall rules list) and zipped. A release fails without it; a dry run warns and goes on without it.
- Its name, size and SHA-256 are in `SHA256SUMS`, in `latest.json` as an `engine_pack` entry (the Tauri updater ignores keys it does not know), and **built into the tray app** at compile time. The built-in value is the one the tray trusts: it arrives inside the installer, whose update signature the updater checks (ADR-0036).
- A file of 2 GiB or more fails the release with one line. Then the CUDA libraries become a second file, as ADR-0036 foresaw, by a later record.

**The tray adds it, on request** (a planned package, `docs/plan/p1-24-tray-download-the-engine-pack.md`):
- Settings › Scanning shows `Add the scan engine` with its size, when no pack is installed. A person's click downloads `https://github.com/<owner>/<repo>/releases/download/vX.Y.Z/Refab_X.Y.Z_engine-pack.zip` for the tray's own version X.Y.Z, so the pack always matches the app's firewall list and worker.
- The tray checks the download's size and SHA-256 against the built-in values before it opens it, unpacks it into a staging folder under `<install>\engines\`, checks `engine.json` and that every program is one the firewall rules cover, then moves it into place as `<install>\engines\alicevision\` and tells the server, which reads the manifest again. No administrator prompt: the folder is the person's own, and the rules are already in place (ADR-0042).
- Never while a scan runs. `Remove the scan engine` deletes the folder. After an update whose pack differs, the tray offers `Update the scan engine`.
- The installer no longer offers the pack. Uninstall removes `<install>\engines\` (not during an update).
- The download is the second contact with GitHub after the update check (ADR-0028); it sends nothing about the person and happens only on a click.

**Open CASCADE's source.**
- `engine-pack.yml`'s OCP wheel job builds Open CASCADE from a clone of its tag whose commit is pinned, and writes `occt-<version>-source.tar.gz` from that commit's files, reproducibly (`tools/ocp-wheel/occt_source.py`): the SHA-256 of its uncompressed tar is pinned in the workflow, so any change to the source fails the job. It holds `OCCT-<tag>/` (the upstream tree, unmodified) and `REFAB-SOURCE.txt` (the tag, the commit, "no patches", the build settings). It is kept as an artifact of the same run as the wheel.
- Each release carries that file, taken from the same run as the wheel in the workers folder, checked against its pin. A release fails without it.
- The notices' Open CASCADE paragraph and the wheel's `OCP/licenses/README.txt` name it as the place of the exact source. If we ever patch Open CASCADE, the patches go into the same file (ADR-0032).

### Consequences
- Good: installs and updates stay the size of the app; only people who scan download the engine, once per version that changes it.
- Good: the pack the tray runs is checked against a value inside the signed installer, not only against a file on the web.
- Good: Open CASCADE's exact source is beside every installer, from the same CI run as the libraries.
- Bad: scanning needs one more step (`Add the scan engine`) and an internet connection to GitHub at that moment.
- Bad: each release stores the pack again (free on a public repository), and a release needs a recent `engine-pack.yml` run on `main` (run it by hand if its artifact is older than 30 days).
- Neutral: until the tray's download is built (P1-24), a tester copies the pack folder into `<install>\engines\alicevision\` by hand (`hardware-test-install.md`).

## More Information
- `docs/specs/releases.md` (the release files and steps), `docs/specs/worker-protocol.md` ("The engine pack and compute tier inputs"), `docs/specs/desktop-app.md` (Settings › Scanning), `docs/licensing.md` item 7.
- `tools/release/ci_artifacts.py`, `tools/release/release.py engine-pack`, `tools/ocp-wheel/occt_source.py`.
