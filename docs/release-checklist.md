# Release checklist

The owner publishes a draft release only when every box is ticked (ADR-0036, "Closed until green"). Copy this list into the draft's description and tick it there. How the pipeline works: `docs/specs/releases.md`.

## Before tagging (once per release)
- [ ] `CHANGELOG.md`'s `Unreleased` section has this version's notes, in plain words.
- [ ] On `main`, with a clean tree: `just release X.Y.Z`. It runs `just release-check`, bumps every version file, moves the notes under `X.Y.Z`, commits and tags `vX.Y.Z`. Then `git push origin main vX.Y.Z`.
- [ ] First release only: the updater public key is in `apps/bridge/src-tauri/tauri.conf.json` (`plugins.updater.pubkey`, not `REFAB_UPDATER_PUBKEY_PLACEHOLDER`), and the secrets of owner-setup item 5 are set. Without the updater key the release stops at its first step.
- [ ] First Play release only: Google takes the app's first AAB only by hand. Upload it in the Play Console (internal testing), from the `release-android` artifact of the release run; later versions go up from the workflow.

## Automatic (the release workflow shows these)
- [ ] The release workflow passed on the tag: check, CI, both builds, notices, manifest, checksums, attestations and the draft (and the Play upload, when its secret is set).
- [ ] The draft has every file: installer and `.sig`, `latest.json`, the APK, `SHA256SUMS`, `THIRD-PARTY-NOTICES.txt`.
- [ ] The draft's notes do not say **Incomplete** (the APK is signed with the app-signing key, and the AAB went to Play internal testing).
- [ ] The installer is signed, or the release notes say it is not and how to get past SmartScreen.
- [ ] Downloaded files match: `sha256sum -c SHA256SUMS` in the folder with the downloads, and (public repository) `gh attestation verify Refab_X.Y.Z_x64-setup.exe --repo MHughesDev/refab`.

## By hand
- [ ] On a clean Windows PC (or a fresh user), the README's install steps work from the draft's installer: install, open, turn on phone access, pair a phone, add a printer.
- [ ] Updating from the previous published version works: the update is offered, refused while a printer is active, and installed when idle; the data survives.
- [ ] The hardware checklist (`docs/plan/hardware-checklist-ender3.md`) passed on this version, with its safety steps.
- [ ] No open issue labelled `safety`.
- [ ] Google Play: the build is in internal testing and installs over the previous one.

## Google Play store (the first Play release, and whenever any of these changed)
- [ ] `just store-check` passes: the listing's blocks are within Play's limits (`docs/store/play-listing.md`).
- [ ] The Play Console's main store listing matches `docs/store/play-listing.md`: name, short and full description, category, contact email, website, and the privacy policy URL `https://github.com/MHughesDev/refab/blob/main/docs/privacy.md`.
- [ ] The screenshots are the list in `play-listing.md`, from this version, with no ID, IP address, real name or key on screen.
- [ ] `docs/privacy.md` says everything this version sends and where (a new destination, a new kind of data or a new permission changes it first).
- [ ] The Data safety form matches `docs/store/data-safety.md`, with the owner's choice on its decisions 1 and 2.
- [ ] `aapt dump permissions` on this version's APK lists only the permissions `data-safety.md` says are needed (`CAMERA`, `INTERNET`); any other is blocked in `apps/mobile/app.json` (`blockedPermissions`) or explained in `data-safety.md`. The camera prompt's text says what the camera is used for.
- [ ] The App access instructions for Play's reviewers (in `play-listing.md`) still work with this version.

## Publishing
1. GitHub: **Publish release** on the draft (not "pre-release": installed apps only see the latest published release).
2. Play Console: promote the build to the next track when ready.
3. If something is wrong after publishing: do not delete the release (installed apps may be fetching it). Publish a fixed `X.Y.Z+1` instead.
4. If something is wrong before publishing: delete the draft and its tag (`git push --delete origin vX.Y.Z`), fix it on `main`, and release the next version. A tag is never moved.
