# Notice-only licences are allowed for the workers' Python packages too

## Status
Accepted (2026-12-03). The owner gave the orchestrator authority for decisions like this one. Extends ADR-0034 to the Python package check. ADR-0030's licence policy is otherwise unchanged.

## Context and Problem Statement
ADR-0034 allows a set of notice-only licences in **native code** inside the Windows install: BSL-1.0, IJG, libpng-2.0, libtiff, bzip2-1.0.6, 0BSD, FTL and MIT-CMU. Their only condition is to keep a copyright and permission notice, which the install's notices already do.

The **Python package** check (`check_licenses.py python`, over `services/workers`) still allows only `permissive.txt`. Two packages the Photos → CAD workers need would fail it:
- NumPy declares `BSD-3-Clause AND 0BSD AND MIT AND Zlib AND CC0-1.0`;
- Pillow, pulled in by build123d, declares `MIT-CMU`.

The same licence, then, is allowed in a DLL inside a package but refused for the package itself. P1-07 (mesh) and P1-08 (CAD) would stop on this.

## Decision Drivers
- One consistent rule per licence, wherever the code sits in the install.
- Keep GPL, AGPL and unknown licences out without exception (CLAUDE.md, ADR-0030).
- No change for the phone app or the Rust code, whose lists stay as they are.

## Considered Options
1. **Allow ADR-0034's notice-only licences in the workers' Python package check** (chosen).
2. Add 0BSD and MIT-CMU to `permissive.txt`: widens the phone app and the Rust code too, for no need.
3. A per-package exception list: more upkeep for the same result.

## Decision Outcome
Chosen: option 1.
- `check_licenses.py python` accepts `permissive.txt` plus the notice-only licences of ADR-0034.
- Its self-test `test_notice_only_licences_pass_for_python_packages` checks that NumPy's and Pillow's licences pass, and that a non-commercial licence or one requiring GPL still fails.
- The notices of these packages ship with the workers, as for every other package.
- GPL never; LGPL only by name in `workers-copyleft.txt` (Open CASCADE, ADR-0032); AGPL never. All unchanged.

### Consequences
- **Good:** P1-07 and P1-08 can use NumPy, SciPy and build123d's dependencies without a special case.
- **Good:** one rule per licence across native files and Python packages.
- **Bad:** none of note. These licences ask only for a notice.
