# SciPy's bundled licences are allowed in the workers' native files

## Status
Accepted (2026-12-03). The owner gave the orchestrator authority for decisions like this one. Extends ADR-0034's notice-only set, for the workers' native files only; the reasoning matches ADR-0039. ADR-0030's licence policy is otherwise unchanged.

## Context and Problem Statement
The CAD worker ships build123d with what it needs, only with Refab's own OCP wheel (ADR-0032, ADR-0034, P1-18). That closure includes **SciPy 1.18.1**. The native-file check (`check_licenses.py native`, docs/licensing.md item 6) fails on about 106 of SciPy's own extension modules, because SciPy builds code into them under licences that are neither in `permissive.txt` nor in ADR-0034's list:

- **Qhull** (SPDX `Qhull`), built into `scipy/spatial`;
- **xsf** (`BSD-3-Clause AND MIT AND BSD-3-Clause-LBNL AND Apache-2.0 WITH LLVM-exception`), built into `scipy/special`: Cephes (BSD-3-Clause), Faddeeva (MIT), qd (BSD-3-Clause-LBNL) and Kokkos mdspan (Apache-2.0 WITH LLVM-exception).

The texts this record is based on, read from the files PyPI serves for SciPy 1.18.1, with the hashes in `uv.lock`:
- in the wheel `scipy-1.18.1-cp313-cp313-win_amd64.whl` (SHA-256 `559ed65f…fe28`): `scipy-1.18.1.dist-info/LICENSE.txt` (SciPy's BSD-3-Clause, then OpenBLAS, LAPACK and the GCC runtime; its section for the bundled sources is empty) and `scipy/spatial/qhull_src/COPYING_QHULL.txt` (Qhull's licence);
- in the source `scipy-1.18.1.tar.gz` (SHA-256 `52c4b742…7307`): `LICENSES_bundled.txt` (which names Qhull with `License: Qhull` and xsf with the expression above), `subprojects/xsf/LICENSE` (BSD-3-Clause) and `subprojects/xsf/LICENSES_bundled.txt` (Cephes, Faddeeva, qd, mdspan, each with its licence), and `subprojects/qhull_r/libqhull_r/COPYING.txt` (the same Qhull licence as in the wheel).

What the licences ask:
- **Qhull** (permissive, with notice duties): keep all copyright notices; distribute a copy of its COPYING text with any copy of Qhull, including software that includes it; note any modification; with software that includes Qhull, give notice that the original source may be obtained from www.qhull.org; no warranty.
- **BSD-3-Clause-LBNL**: BSD-3-Clause's three conditions (keep the notice, reproduce it with binaries, no endorsement), plus a clause that anyone who chooses to share their own enhancements with Lawrence Berkeley National Laboratory, or publicly without a separate licence, grants LBNL a licence to them. It never obliges anyone to share anything.
- **Apache-2.0 WITH LLVM-exception**: Apache-2.0, with the exception lifting its notice requirements for compiled forms. An exception only adds permissions; the checker already reads it as Apache-2.0.

None is copyleft. They are of the same kind as ADR-0034's notice-only licences (BSL-1.0, IJG, libpng-2.0 and others): permissive, with a notice to keep.

## Decision Drivers
- The CAD worker is core to v1 (ADR-0031), and build123d needs SciPy.
- Licences checked by CI, file by file, not by memory (ADR-0034).
- Keep GPL, AGPL and unknown licences out without exception; LGPL only for Open CASCADE (ADR-0032).
- No change for the phone app or the Rust code, whose lists stay as they are.

## Considered Options
1. **Allow `Qhull`, `BSD-3-Clause-LBNL` and `Apache-2.0 WITH LLVM-exception` in the workers' native files, and ship their notices** (chosen).
2. Add them to `permissive.txt`: widens the phone app and the Rust code too, for no need (as ADR-0039 found for 0BSD and MIT-CMU).
3. A build123d set without SciPy, or our own SciPy build without Qhull and xsf: build123d's dependencies need SciPy, and `scipy.spatial` and `scipy.special` are core to it; a source build of SciPy on Windows is a large job for licences that ask only for a notice.

## Decision Outcome
Chosen: option 1.
- `check_licenses.py native` accepts `Qhull`, `BSD-3-Clause-LBNL` and `Apache-2.0 WITH LLVM-exception` (`WORKERS_NATIVE_ALLOWED`), on top of `permissive.txt` and ADR-0034's list. Not in the Python package check, not in `permissive.txt`, not in the engine pack's list (`tools/engine-pack/licences.py`), which have no need of them.
- `services/workers/packaging/reviewed-licences.toml` maps every SciPy module (`**/scipy/**/*.pyd`) to one expression, the union of the compiled-in entries of SciPy's `LICENSES_bundled.txt`, for SciPy 1.18.1 only: an upgrade fails the check until a person reads the new version's lists.
- How each Qhull duty is met:
  - **Copyright notices intact:** Refab installs SciPy's wheel as published and changes none of its files.
  - **The COPYING text with every copy:** SciPy's wheel carries it (`scipy/spatial/qhull_src/COPYING_QHULL.txt`), and `package.py` copies it to the workers folder's notices, `licenses/qhull/COPYING.txt`. A SciPy without it fails the build.
  - **Modifications:** Refab makes none, so it has nothing to note; a change SciPy made to its copy is SciPy's to note, in its source.
  - **Where the original source is:** `licenses/qhull/SOURCE.txt` says that Qhull's original source may be obtained from www.qhull.org, and where SciPy's copy is (its v1.18.1 source).
- The BSD-3-Clause-LBNL and xsf notices: SciPy's wheel leaves `LICENSES_bundled.txt` and xsf's texts out, so they are kept in `services/workers/packaging/notices/scipy-1.18.1/` (copied unmodified from the source distribution) and `package.py` copies them to `licenses/scipy/`. Refab does not modify qd, so its enhancements clause does not come into play.
- The self-tests (`test_scipys_modules_pass_by_adr_0041`) check that SciPy's modules pass with the committed rule, that an unknown licence, GPL, AGPL or another SciPy version still fails, and that `Qhull` and `BSD-3-Clause-LBNL` do not pass the `permissive.txt` lists.
- GPL never; LGPL only by name for Open CASCADE (ADR-0032); AGPL never. All unchanged.

### Consequences
- **Good:** the CAD worker's packages pass the native check, which now blocks in the engine-pack workflow, CI and the release build.
- **Good:** each notice the licences ask for ships in the workers folder, from the files SciPy publishes.
- **Bad:** a SciPy upgrade needs its bundled-licence lists read again and the notices folder renamed; the build and the check fail until then, which is the point.
- **Bad:** one licence expression for every SciPy module is coarser than reality (Qhull is only in `scipy/spatial`). It overstates; it never understates.
