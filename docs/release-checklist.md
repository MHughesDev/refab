# Release checklist

The owner publishes a draft release only when every box is ticked (ADR-0036, "Closed until green"). Copy this list into the draft's description and tick it there.

## Automatic (the release workflow shows these)
- [ ] The release workflow passed on the tag: CI, both builds, notices, manifest, checksums and attestations.
- [ ] The draft has every file: installer and `.sig`, `latest.json`, the APK, `SHA256SUMS`, `THIRD-PARTY-NOTICES.txt`.
- [ ] The installer is signed, or the release notes say it is not and how to get past SmartScreen.

## By hand
- [ ] On a clean Windows PC (or a fresh user), the README's install steps work from the draft's installer: install, open, turn on phone access, pair a phone, add a printer.
- [ ] Updating from the previous published version works: the update is offered, refused while a printer is active, and installed when idle; the data survives.
- [ ] The hardware checklist (`docs/plan/hardware-checklist-ender3.md`) passed on this version, with its safety steps.
- [ ] No open issue labelled `safety`.
- [ ] `CHANGELOG.md` has this version's section, in plain words.
- [ ] Google Play: the build is in internal testing and installs over the previous one.

## Publishing
1. GitHub: **Publish release** on the draft (not "pre-release": installed apps only see the latest published release).
2. Play Console: promote the build to the next track when ready.
3. If something is wrong after publishing: do not delete the release (installed apps may be fetching it). Publish a fixed `X.Y.Z+1` instead.
