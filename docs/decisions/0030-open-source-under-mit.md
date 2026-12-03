# Refab is open source under the MIT licence

## Status
Accepted (2026-12-02). Owner's decision. Amends ADR-0013 (the product is no longer a subscription for now; its dependency rules stay) and ADR-0028 (how Refab is sold is no longer an open question for now).

## Context and Problem Statement
Refab was planned as a commercial subscription product, with its own code under a proprietary licence (`LicenseRef-Proprietary`, `UNLICENSED`) and "how Refab is sold without accounts" left open for M4 (ADR-0028). The owner decided that, as of now, Refab is open source under the MIT licence. What changes, and what stays?

## Decision Drivers
- The owner's direction: open source, MIT, now.
- Keep every dependency rule that protects what we ship (ADR-0013, `docs/licensing.md`).
- Keep the door open to a later build, such as a Refab cloud server, without relicensing anything we depend on.

## Considered Options
1. **MIT for all of Refab's own code; keep the dependency policy unchanged** (chosen).
2. MIT, and relax the dependency policy to allow GPL or LGPL: our binaries would then carry those terms, and an MIT project would ship non-MIT code in its install and app.
3. Apache-2.0: adds a patent grant, but the owner chose MIT.

## Decision Outcome
Chosen: option 1.

- `LICENSE` at the repository root is the MIT licence. Every package of ours declares `MIT`: the Rust workspace (`license = "MIT"`, inherited by every crate), the npm packages and the Python workers.
- **The dependency policy does not change.** Nothing GPL, LGPL or AGPL ships, in the Windows install or the app; MPL-2.0 stays file-level; AGPL slicers are only ever called, unmodified, through their command line; no code is copied from AGPL projects (Kiln, Obico, OctoPrint). Every dependency we ship is then compatible with distributing Refab under MIT.
- Third-party notices still ship with the Windows install and the app (`docs/licensing.md`, item 7).
- Third-party APIs (the model API the Assistant calls with the user's own key) still need terms that allow this use.
- Making the GitHub repository public is a separate step the owner takes; this decision only sets the licence.

## Consequences
- Good: anyone may use, change and redistribute Refab; contributions come in under the same terms.
- Good: nothing we depend on changes, so CI's licence checks stay as they are.
- Bad: anyone may also build a competing product from it. A later paid offering (such as a cloud server) has to stand on its own service, not on the code being closed.
- Neutral: this is "as of now"; a later change of licence for future versions needs its own ADR, and code already released under MIT stays MIT.
