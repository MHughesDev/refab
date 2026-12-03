# Releases: building, publishing and updating with no servers (draft v0)

How a Refab version is built, published on GitHub and Google Play, and updated on the user's PC (ADR-0036). Nothing here needs a server the owner runs.

## For the user
1. Open the repository on GitHub and choose **Releases** (the README's **Download for Windows** link opens the latest).
2. Download `Refab_X.Y.Z_x64-setup.exe` and run it. Refab installs for the current user (no administrator prompt), then opens.
3. On the phone, install **Refab** from Google Play, or `Refab_X.Y.Z.apk` from the same release.
4. In the Refab window on the PC, choose **Phones & agents → Turn on phone access**, then scan the QR code with the phone.
5. Add a printer, on the phone or the PC.

There is no account and no sign-in. The phone talks only to the PC.

## Versions and tags
- Versions are `X.Y.Z` (semantic versioning). Before 1.0, any minor version may change behaviour.
- One version number covers all of it: the Windows app, the server, the bridge, the phone app (`versionName`, with `versionCode` = X·10000 + Y·100 + Z) and the protocol's compatibility range.
- A release is the tag `vX.Y.Z` on a commit of `main`. `just release X.Y.Z` bumps every version file in one commit and makes the tag; the owner pushes it.
- The phone and the PC tell each other their versions when they connect. An incompatible pair shows one line on both, saying which side to update.

## The release workflow (`.github/workflows/release.yml`)
Runs on a pushed `v*` tag, and by hand (`workflow_dispatch`) for a dry run that publishes nothing.
1. **Check.** The tag matches the version files, and the commit is on `main`.
2. **CI.** The whole `ci.yml`, called as a reusable workflow on the tagged commit. Any failure stops the release.
3. **Build Windows** (`windows-latest`):
   - `tauri build` with the NSIS bundle, per-user install (`installMode: currentUser`), the server as a sidecar, the worker runtime and the engine pack (as P1 adds them), and WebView2 bootstrapping;
   - with `createUpdaterArtifacts`, it also writes the update signature, using `TAURI_SIGNING_PRIVATE_KEY` and its password from Actions secrets;
   - code signing runs only when signing is configured (`releases.signing` in the repository variables: `none`, `signpath` or `certificate`); `none` leaves the installer unsigned.
4. **Build Android** (`ubuntu-latest`):
   - the release APK and AAB, signed with the app-signing key from Actions secrets (`ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`, `ANDROID_KEY_PASSWORD`);
   - without those secrets, the job builds an unsigned test APK and the release is marked incomplete.
5. **Notices.** The third-party notices for everything shipped, from the licence checks (`docs/licensing.md`).
6. **Manifest.** `latest.json` in the Tauri updater format: `version`, `notes` (the release notes' first lines), `pub_date`, and `platforms.windows-x86_64` with the installer's URL on this release and its signature.
7. **Checksums and provenance.** `SHA256SUMS` over every file, and a build provenance attestation per file (`actions/attest-build-provenance`).
8. **Draft release.** A GitHub release, as a **draft**, named `Refab X.Y.Z`, with these files:
   - `Refab_X.Y.Z_x64-setup.exe` and its `.sig`;
   - `latest.json`;
   - `Refab_X.Y.Z.apk`;
   - `SHA256SUMS`;
   - `THIRD-PARTY-NOTICES.txt`.

   The release notes come from `CHANGELOG.md`'s section for X.Y.Z.
9. **Play upload**, only when `PLAY_SERVICE_ACCOUNT_JSON` is set: the AAB goes to the **internal testing** track as a draft release of that track. Nothing is promoted automatically.

Every action in both workflows is pinned to a full commit SHA. The workflows' tokens have only the permissions each job needs (`contents: write` only in the draft-release job; `id-token: write` and `attestations: write` only for the attestations). No secret is printed. A step that handles a secret runs no third-party script.

## Publishing (the owner, by hand)
- **GitHub:** open the draft, check it against `docs/release-checklist.md`, then **Publish release**. Only then does it become **Latest**, and installed apps see it.
- **Google Play:** in the Play Console, promote the build from internal testing to closed testing, and later to production.
- While Refab is in testing, nothing is published (ADR-0036, "Closed until green"). Testers get the draft's files (repository collaborators) or a CI run's artifacts.

## Updates (the Windows app)
- The updater (`tauri-plugin-updater`) reads one endpoint, built in at compile time: `https://github.com/<owner>/<repo>/releases/latest/download/latest.json`. `<owner>/<repo>` is a build setting, `MHughesDev/refab` by default, so a fork can serve its own updates.
- The updater public key is in `tauri.conf.json`. A manifest or installer whose signature does not verify is ignored, and Settings → Updates shows `Update could not be checked` with one line.
- **When it checks:** at start-up, after 10 minutes, then once a day, while `Check for updates daily` is on; and on `Check now`. A check sends no data about the user, beyond what any HTTPS request to GitHub carries.
- **What the person sees:**
  - `Update available · X.Y.Z` in the sidebar's PC panel, and in Settings → Updates with the release notes, `Install` and `Install when idle`.
  - Nothing is downloaded or installed without one of those clicks.
- **When it installs:** only while no printer is active (printing, paused, preparing, or a heater target above 0) and no job is `delivering` or `starting`. `Install when idle` waits for that state. `Install` with a printer active is refused, with one line saying which printer.
- **How it installs:**
  1. The app downloads the installer.
  2. It verifies the signature.
  3. It asks the server to shut down cleanly; the server finishes its writes and stops.
  4. It stops the bridge, which disconnects the printers without sending anything.
  5. It runs the installer in passive mode, and the new version starts.
  6. Migrations run at the new server's start, never mid-print (M1-06).
- **Data:** the data folder (`%LOCALAPPDATA%\Refab`) is never touched by an install, update or uninstall. Uninstall leaves it, and says so.
- **No downgrade** through the updater. Installing an older version by hand keeps the data. A database newer than the server refuses to start with one plain line, and the person can restore a back-up.

## Android
- `applicationId` `app.refab.mobile` (the current package; it cannot change once on Play); the minimum and target SDKs follow Google Play's current target-API rule, checked at each release.
- The phone app checks nothing online for updates; Play or the person updates it.
- Play needs a privacy-policy URL: the `docs/privacy.md` page on GitHub. The Play listing's text and screenshots are in `apps/mobile/store/` (M4).

## Secrets (GitHub Actions; set by the owner, `owner-setup.md`)

| Secret | What | Without it |
|---|---|---|
| `TAURI_SIGNING_PRIVATE_KEY`, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | The updater key (`tauri signer generate`) | The release fails: an unsigned update is never published |
| `ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`, `ANDROID_KEY_PASSWORD` | The app-signing key | Unsigned test APK, release marked incomplete |
| `PLAY_SERVICE_ACCOUNT_JSON` | A Play Console service account with release rights on this app | No Play upload |
| Signing service settings, if any (`SIGNPATH_*` or the CA's) | Windows code signing | Unsigned installer |

None of these is ever written to a file in the repository, printed or passed to a step that does not need it.

## Tests
- `release.yml` dry run (`workflow_dispatch`) on every change to the workflow, with throwaway keys: it builds, signs with the throwaway updater key, and writes `latest.json` and `SHA256SUMS`. A test verifies the signature, the checksums and the manifest's shape, and creates no release.
- An updater test in the app:
  - a manifest with a bad signature is ignored;
  - an update is refused while a simulated printer is active;
  - `Install when idle` waits and then runs once.
- The version files agree (`just release --check`).
