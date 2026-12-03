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
- Versions are `X.Y.Z` (semantic versioning, no pre-release suffix). Before 1.0, any minor version may change behaviour. Y and Z stay below 100, so the phone's `versionCode` is unique.
- One version number covers all of it: the Windows app, the server, the bridge, the phone app (`versionName`, with `versionCode` = X·10000 + Y·100 + Z) and the protocol's compatibility range.
- **The version files** hold it, and must agree:
  - `Cargo.toml`, `[workspace.package] version` (the server and the bridge report it), and the workspace crates' entries in `Cargo.lock`;
  - `apps/bridge/src-tauri/tauri.conf.json`, `version` (the installer's name and the updater's version);
  - `apps/mobile/app.json`, `expo.version` and `expo.android.versionCode`.

  The npm and Python packages are private and never published; their `version` fields stay `0.0.0` and are not version files. The protocol's compatibility range is `PROTOCOL_VERSION` in `packages/protocol`, an integer changed by the protocol's own spec, not by a release.
- `just release-check` checks that the version files agree, and runs the release tools' tests (`tools/release`). CI runs it on every push.
- A release is the tag `vX.Y.Z` on a commit of `main`. `just release X.Y.Z` (on `main`, with a clean tree) bumps every version file, moves `CHANGELOG.md`'s `Unreleased` section under `X.Y.Z`, commits that in one commit and makes the annotated tag; the owner pushes both (`git push origin main vX.Y.Z`). It refuses a version lower than the current one, a tag that exists, or an empty changelog section.
- The phone and the PC tell each other their versions when they connect. An incompatible pair shows one line on both, saying which side to update.

## The release workflow (`.github/workflows/release.yml`)
Runs on a pushed `v*` tag (a **release**), and as a **dry run** that publishes nothing: by hand (`workflow_dispatch`), and on every push that changes `release.yml` or `tools/release/**`. A dry run uses throwaway keys made inside the job, skips the CI call (`ci.yml` runs on every push by itself, and its `release-check` job runs `just release-check`), the attestations, the GitHub release and the Play upload, and keeps its files as the run's artifacts for 7 days.
1. **Check.** The version files agree and `just release-check` passes. For a release also: the tag is `v` + that version, the commit is on `main`, `tauri.conf.json` holds a real updater public key (not the placeholder), and the updater key secret is set. Any of these failing stops the release, with one line saying which.
2. **CI.** The whole `ci.yml`, called as a reusable workflow on the tagged commit (release only). Any failure stops the release.
3. **Build Windows** (`windows-latest`):
   - `just tray-installer`, the same recipe CI uses: `tauri build` with the NSIS bundle, per-user install (`installMode: currentUser`), the server as a sidecar, the worker runtime and the engine pack (as P1 adds them), and WebView2 bootstrapping;
   - code signing runs only when signing is configured (`RELEASE_SIGNING` in the repository variables: `none`, `signpath` or `certificate`; GitHub variable names allow only letters, digits and `_`). Unset or `none` leaves the installer unsigned. `signpath` and `certificate` fail the job with one line until the owner's choice is wired in (owner-setup item 2);
   - then the update signature: `tauri signer sign --app-version X.Y.Z` over the final installer, with `TAURI_SIGNING_PRIVATE_KEY` and its password from Actions secrets. This is the same signature `createUpdaterArtifacts` makes, but in its own step after the build, so the key is never in the environment of the build (pnpm, Vite, Cargo build scripts). `createUpdaterArtifacts` is therefore `false` in `tauri.conf.json`;
   - the signature is checked against the updater public key in `tauri.conf.json` (in a dry run, the throwaway key's).
4. **Build Android** (`ubuntu-latest`):
   - `just mobile-apk` (as CI) and `gradlew bundleRelease`: the release APK and AAB, which the build signs with the template's debug key;
   - then they are re-signed with the app-signing key from Actions secrets (`ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`, `ANDROID_KEY_PASSWORD`): the APK by `apksigner`, the AAB by `jarsigner` after its debug signature is removed. Only the JDK's and the Android SDK's own tools see the key, never Gradle and its plugins. The certificate in both is checked against the keystore's;
   - without those secrets, the APK stays the debug-signed test APK, no AAB is uploaded, and the release notes say the release is **incomplete**.
5. **Notices.** `THIRD-PARTY-NOTICES.txt`: every third-party package shipped, with its version, licence and licence files: the Rust crates built into `refab-bridge` and `refab-api` for Windows (`cargo metadata`, normal dependencies only), and the npm production packages of the tray window and the phone app (`pnpm licenses list --prod`, without the build-only packages of `docs/licensing.md`). The licence checks (`just licenses`) guarantee every one is on the allow-list.
6. **Manifest.** `latest.json` in the Tauri updater format: `version`, `notes` (the first five lines of the release notes), `pub_date`, and `platforms.windows-x86_64` with the installer's URL on this release (`https://github.com/<owner>/<repo>/releases/download/vX.Y.Z/Refab_X.Y.Z_x64-setup.exe`) and its signature (the `.sig` file's text).
7. **Checksums and provenance.** `SHA256SUMS` over every file (`sha256sum` format), checked with the manifest and the signature before anything is released. A build provenance attestation per file (`actions/attest-build-provenance`), release only. Attestations need a public repository; while the repository is private the step is skipped and the release notes say so.
8. **Draft release.** A GitHub release, as a **draft**, named `Refab X.Y.Z`, with these files:
   - `Refab_X.Y.Z_x64-setup.exe` and its `.sig`;
   - `latest.json`;
   - `Refab_X.Y.Z.apk`;
   - `SHA256SUMS`;
   - `THIRD-PARTY-NOTICES.txt`.

   The release notes come from `CHANGELOG.md`'s section for X.Y.Z, followed by the release checklist's pointer and any of: unsigned installer, incomplete Android, no attestations. The workflow never publishes and never marks a pre-release.
9. **Play upload**, only when `PLAY_SERVICE_ACCOUNT_JSON` is set and the AAB was signed: the AAB goes to the **internal testing** track as a draft release of that track, through the Google Play Developer API (an edit: upload the bundle, set the track, commit). The upload is `tools/release/play_upload.py`, Python's standard library and `openssl` only, so the service account's key reaches no third-party code. Nothing is promoted automatically. Google requires the app's first AAB to be uploaded by hand in the Play Console; the API takes the later ones.

Every action in both workflows is pinned to a full commit SHA. The workflows' tokens have only the permissions each job needs (`permissions: {}` at the top of `release.yml`; `contents: read` for the checks and builds; `contents: write` only in the draft-release job; `id-token: write` and `attestations: write` only for the attestations). No secret is printed: a secret reaches a step only through that step's `env`, never inside a `run` script's text, and a generated throwaway password is masked (`::add-mask::`). A step that handles a secret runs no third-party script, only the tool that needs the key (`tauri signer`, `apksigner`, `jarsigner`, `keytool`, `openssl`). Release builds use no caches. A test (`tools/release`) reads the workflows and fails on an unpinned action, a wider permission, a secret in a script, or a non-draft release.

## Publishing (the owner, by hand)
- **GitHub:** open the draft, check it against `docs/release-checklist.md`, then **Publish release**. Only then does it become **Latest**, and installed apps see it.
- **Google Play:** in the Play Console, promote the build from internal testing to closed testing, and later to production.
- While Refab is in testing, nothing is published (ADR-0036, "Closed until green"). Testers get the draft's files (repository collaborators) or a CI run's artifacts.

## Updates (the Windows app)
- The updater (`tauri-plugin-updater`) reads one endpoint, built in at compile time: `https://github.com/<owner>/<repo>/releases/latest/download/latest.json`. `<owner>/<repo>` is a build setting, `MHughesDev/refab` by default, so a fork can serve its own updates.
- The updater public key is in `tauri.conf.json` (`plugins.updater.pubkey`). Until the owner makes the key (owner-setup item 5) it holds the placeholder `REFAB_UPDATER_PUBKEY_PLACEHOLDER`, and a release refuses to run. A manifest or installer whose signature does not verify is ignored, and Settings → Updates shows `Update could not be checked` with one line.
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
| `ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`, `ANDROID_KEY_PASSWORD` | The app-signing key | Debug-signed test APK, no Play upload, release marked incomplete |
| `PLAY_SERVICE_ACCOUNT_JSON` | A Play Console service account with release rights on this app | No Play upload |
| Signing service settings, if any (`SIGNPATH_*` or the CA's), chosen by the variable `RELEASE_SIGNING` | Windows code signing | Unsigned installer |

None of these is ever written to a file in the repository, printed or passed to a step that does not need it. The keystore is decoded into the runner's temporary folder for the signing step only and deleted after it, even when the step fails.

## Tests
- `release.yml` dry run on `workflow_dispatch` and on every push that changes the workflow or `tools/release`, with throwaway keys: it builds the installer, the APK and the AAB, signs them with the throwaway keys, and writes `latest.json` and `SHA256SUMS`. `tools/release/release.py verify` checks the signature, the checksums and the manifest's shape. It creates no release.
- `tools/release` tests (`just release-check`): `latest.json` matches the Tauri format and its signature verifies (against a signature made by `tauri signer`), the version files agree, a tag that does not match them is refused, `just release` bumps every file and refuses what it should, the changelog section is extracted, the notices list what ships, the Play upload sends the right requests and never prints the key, and every action in the workflows is pinned and every job's permissions are minimal.
- An updater test in the app:
  - a manifest with a bad signature is ignored;
  - an update is refused while a simulated printer is active;
  - `Install when idle` waits and then runs once.
