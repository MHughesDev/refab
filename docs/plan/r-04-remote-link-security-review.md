# R-04 · Security review of the remote link

**Milestone:** R · **Status:** planned · **Depends on:** R-01, R-02, R-03

## Goal
An independent review of the remote link before release, by a reviewer who did not write it. Read CLAUDE.md, ADR-0055 and `docs/specs/remote-link.md` (especially "Security requirements"), then the code in `packages/link`, `services/api/src/remote`, the listener refactor in `services/api/src/listen`, `apps/mobile/native/refab-link`, `apps/mobile/modules/refab-link` and the Windows app's switch.

1. Threat model: an internet attacker who knows the port; one on the same Wi-Fi as the phone; a DHT observer; a malicious STUN server or DHT node; a stolen phone; a removed phone; a compromised agent on the PC (must not be able to turn the link or a phone's remote access on).
2. Check each security requirement in the spec against the code and its tests; add missing tests; fix what is wrong (in the same package's files), or report it.
3. Crypto review: HKDF labels and domain separation, nonce handling in ChaCha20-Poly1305 (random 12-byte nonces, keys rotate per phone), MAC truncation, constant-time comparisons, replay windows, raw-key verification on both sides.
4. Run the fuzz targets longer (at least 10 minutes each) and the end-to-end NAT test.
5. Write the findings to `docs/research/remote-link-security-review.md`: each finding, its severity, and fixed / accepted (with the owner's reason) / open.

## Done when
- [x] No open finding of high or critical severity (`docs/research/remote-link-security-review.md`)
- [x] The review document is committed and the spec matches the code
