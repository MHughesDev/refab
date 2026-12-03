# Releases: building, publishing and updating with no servers (draft v0)

How a Refab version is built, published on GitHub and Google Play, and updated on the user's PC (ADR-0036). Nothing here needs a server the owner runs.

## For the user
1. Open the repository on GitHub and choose **Releases** (the README's **Download for Windows** link opens the latest).
2. Download `Refab_X.Y.Z_x64-setup.exe` and run it. Refab installs for the current user, then opens. Windows asks once for an administrator's permission (ADR-0042), to add the firewall rules that keep Refab's workers off the network (`worker-protocol.md`, "The firewall rules"); everything else needs none. Without them Refab still installs and runs printers, but designs and scans stay off until the installer is run again and the prompt allowed.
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
   - Refab's OCP wheel, for the CAD worker in the workers folder: the newest unexpired artifact of `.github/workflows/engine-pack.yml` (job "OCP wheel") from a run on `main` of this repository, fetched by `tools/release/ocp_wheel.py` with the job's token (`actions: read`) and handed to the build as `REFAB_OCP_WHEEL`. A release fails without one (`--require`, and `REFAB_REQUIRE_OCP_WHEEL` makes `package.py` fail too): run `engine-pack.yml` by hand first if its last artifact is older than its 30 days. A dry run, and CI's own Windows job, warn and build without the CAD worker's packages;
   - `just tray-installer`, the same recipe CI uses: `tauri build` with the NSIS bundle, per-user install (`installMode: currentUser`), the server as a sidecar, the worker runtime and the engine pack (as P1 adds them), the installer hooks that add and remove the workers' firewall rules (`apps/bridge/src-tauri/windows/hooks.nsh`), and WebView2 bootstrapping;
   - code signing runs only when signing is configured (`RELEASE_SIGNING` in the repository variables: `none`, `signpath` or `certificate`; GitHub variable names allow only letters, digits and `_`). Unset or `none` leaves the installer unsigned. `signpath` and `certificate` fail the job with one line until the owner's choice is wired in (owner-setup item 2);
   - then the update signature: `tauri signer sign --app-version X.Y.Z` over the final installer, with `TAURI_SIGNING_PRIVATE_KEY` and its password from Actions secrets. This is the same signature `createUpdaterArtifacts` makes, but in its own step after the build, so the key is never in the environment of the build (pnpm, Vite, Cargo build scripts). `createUpdaterArtifacts` is therefore `false` in `tauri.conf.json`;
   - the signature is checked against the updater public key in `tauri.conf.json` (in a dry run, the throwaway key's);
   - the workers folder's notices (`release.py workers-notices`), read from `target/workers` as it went into the installer and kept as the artifact `release-workers-notices` for step 5 (details there). A release also fails here without the OCP wheel (`--require-ocp`).
4. **Build Android** (`ubuntu-latest`):
   - `just mobile-apk` (as CI) and `gradlew bundleRelease`: the release APK and AAB, which the build signs with the template's debug key;
   - then they are re-signed with the app-signing key from Actions secrets (`ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`, `ANDROID_KEY_PASSWORD`): the APK by `apksigner`, the AAB by `jarsigner` after its debug signature is removed. Only the JDK's and the Android SDK's own tools see the key, never Gradle and its plugins. The certificate in both is checked against the keystore's;
   - without those secrets, the APK stays the debug-signed test APK, no AAB is uploaded, and the release notes say the release is **incomplete**.
5. **Notices** (`ubuntu-latest`, after the Windows build). `THIRD-PARTY-NOTICES.txt` (`tools/release/notices.py`): every third-party package shipped, with its version and licence, then each licence text once with the packages that carry it:
   - the Rust crates built into `refab-bridge` and `refab-api` for Windows (`cargo metadata`, normal dependencies only);
   - the npm production packages of the tray window and the phone app (`pnpm licenses list --prod`, without the build-only packages of `docs/licensing.md`), A2UI (vendored) and the NSIS stub;
   - **the workers folder** (`<install>\workers`): the embeddable CPython (its version from `runtime.toml`, its `LICENSE.txt` with the bundled libraries' notices), every package in `python\Lib\site-packages` with its version, its licence as `just licenses` reads it (the `License-Expression`, else the classifiers, else the `License` field; the reviewed licence in `reviewed-licences.toml` for one whose metadata says UNKNOWN) and the licence files its `.dist-info` holds, Refab's OCP wheel with the notices in `OCP/licenses`, the notices `package.py` writes to `licenses\` (Qhull's `COPYING.txt` and `SOURCE.txt`, SciPy's and xsf's bundled-licence texts; ADR-0041), and the CCTag marker bank in `refab_workers` (MPL-2.0, with its source and commit). This part is read on the Windows build, from the folder that goes into the installer, because the OCP wheel's files are known only there: `release.py workers-notices` checks the folder against the uv.lock export `package.py` installed from (a package not in it, at another version, or an unconditional pin missing fails) and writes JSON, which this step renders. A package with no licence it can name, a notice folder `notices.py` does not know, or a missing `python\LICENSE.txt` fails the build rather than leave anything out;
   - **Open CASCADE** (ADR-0032), in its own paragraph: LGPL-2.1 with the Open CASCADE exception, unmodified, where its DLLs are (`<install>\workers\python\Lib\site-packages\OCP\occt\`, each named), that the user may replace them with their own build of the same version, and where its source is (the repository and tag named in the wheel's `OCP/licenses/README.txt`); the LGPL 2.1 text and the exception follow with the other licence texts;
   - **the engine pack**: `tauri.conf.json` bundles only the workers folder, so the engine pack is not in the installer, and the file says so and points to the notices inside the pack folder (`licenses\`, `licences.md` and `licences.json`, `manifest.json`). `release.py notices --engine-pack <folder>` lists a pack from its own `licences.json` and notices instead; the step fails if the installer bundles a pack and no folder is given.

   The licence checks (`just licenses`, the native-file check) guarantee every one is on the allow-list; this step only reports them.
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

Every action in both workflows is pinned to a full commit SHA. The workflows' tokens have only the permissions each job needs (`permissions: {}` at the top of `release.yml`; `contents: read` for the checks and builds, plus `actions: read` only for the jobs that fetch the OCP wheel artifact: the Windows build, CI's Windows job and the `ci` job that calls it; `contents: write` only in the draft-release job; `id-token: write` and `attestations: write` only for the attestations). No secret is printed: a secret reaches a step only through that step's `env`, never inside a `run` script's text, and a generated throwaway password is masked (`::add-mask::`). A step that handles a secret runs no third-party script, only the tool that needs the key (`tauri signer`, `apksigner`, `jarsigner`, `keytool`, `openssl`). Release builds use no caches. A test (`tools/release`) reads the workflows and fails on an unpinned action, a wider permission, a secret in a script, or a non-draft release.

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
- **Firewall rules** (P1-22; `worker-protocol.md`, "The firewall rules"): the installer's post-install hook checks the workers' outbound block rules and asks for the administrator prompt only when they are missing or name another folder, so an update into the same folder asks nothing. The uninstaller removes them (one administrator prompt), but not when it runs as part of an update.
- **No downgrade** through the updater. Installing an older version by hand keeps the data. A database newer than the server refuses to start with one plain line, and the person can restore a back-up.

### As built (W-05)
`apps/bridge/src-tauri/src/updater/`. The rules are in the tray's library, over a source (the GitHub release) and the running app, so they are tested on every platform; on Windows the source is `tauri-plugin-updater`, reached only from Rust.
- **The endpoint.** `REFAB_UPDATE_REPOSITORY` (`owner/repo`) at compile time names the repository, `MHughesDev/refab` when it is unset or not an `owner/repo`. The plugin is built without its default features (no system proxy, no zip or tar; TLS through rustls). The window has no `updater:` permission.
- **The key.** The updater reads `plugins.updater.pubkey` from the `tauri.conf.json` it was built with. With the placeholder, Settings → Updates says `Updates are not set up in this build.` and nothing is ever checked or scheduled.
- **Signatures, checked twice.** The manifest itself is not signed (the Tauri format), so "a manifest whose signature does not verify" means:
  - when `latest.json` is read, its `signature` must parse, be made by the built-in key, be the pre-hashed (`ED`) signature `tauri signer` writes, and name the manifest's `version` in its trusted comment (`version:X.Y.Z`, written by `tauri signer sign --app-version`). Otherwise the release is not offered, and the line says why (`Version 0.2.0 was ignored: it was not signed with Refab's update key.`).
  - after the download, before anything is stopped: the whole signature over the installer's bytes, the global signature over the trusted comment, and the version it names (as with the plugin's `requireSignedVersion`). Legacy (`Ed`) signatures are refused. A download that fails is never run and is no longer offered. The plugin checks the download with the same key as well.
  - A version that is not newer than this one (compared as numbers) is `Up to date`: no downgrade.
- **When it checks.** The first automatic check is 10 minutes after start-up (or after `Check for updates daily` is turned on), then every 24 hours while it stays on. The setting is kept in `<data>\updater.json` (`{"check_daily": true}` by default). `Check now` checks whatever the setting. A check never downloads anything, and does nothing while an install waits or runs.
- **Active** (what holds an install back) is the union of this spec and `desktop-app.md`: the bridge core's own state, a printer printing, paused, preparing or finishing, with a job on it, or with a heater target above 0; or a job the server lists (`GET /v1/jobs?active_only=true`) as `delivering` or `starting`. While the server is down only the bridge's state counts (nothing can be delivered). When the server is up but its jobs cannot be read, nothing is installed (`Refab could not read the jobs to check.`).
- **Install.** Refused while anything is active, before anything is downloaded, with one line naming the printer: `Ender 3 is in use. The update installs only while no printer is in use: choose Install when idle.` Otherwise: download, verify, check again that nothing is active (a print may have started during the download), then `shutdown` over the supervision channel (the server finishes the requests in flight and its writes, and exits; it is killed only after the supervisor's 10 s grace), stop the link and the bridge core (the printers are disconnected without anything sent), and start the installer (`installMode: passive`); the app exits and the installer starts the new version. If the installer cannot be started, Refab restarts as it was and says `The update could not be installed.`
- **Install when idle** looks every 5 s; the first time nothing is active it installs as above, once, whatever the outcome. `Don't wait` stops waiting and the update stays offered. `Install` while waiting installs now under the same rule.
- **The window's commands** (each listed in `src/window/command_list.rs` and the capability file): the read `update_status`; and, each with the press of its own control, `check_for_updates` (`Check now`), `set_update_check_daily`, `install_update`, `install_update_when_idle`, `cancel_update_wait` (`Don't wait`). `update_status` answers `{version, state, check_daily, last_checked_ms}` with `state` one of `not_set_up`, `not_checked`, `checking`, `up_to_date`, `available`, `waiting_for_idle` (with `reason`), `downloading`, `installing` (each with `release: {version, notes, pub_date}`), `could_not_check` or `not_installed` (each with `message`). The installer's URL and signature stay in Rust.
- **What the person sees.** The sidebar's PC panel: `v0.1.0 · Checking for updates`, `v0.1.0 · Up to date`, `Update available · 0.2.0`, `Installs when idle · 0.2.0`, `Installing 0.2.0` (downloading or installing), `Update could not be checked`, `Update not installed`, or `v0.1.0` alone before the first check and in a build without the key. The window reads the state every 10 s. Home's `This PC` keeps its own update word until its package moves it to this line. Settings → Updates: the version, the state with its line, the release notes of an update, `Install` (primary) and `Install when idle`, `Don't wait` while waiting, `Check now` and `Check for updates daily`.
- **Tests** (`apps/bridge/src-tauri/tests/updater.rs`, with the release tools' `tauri signer` fixtures): `bad_signature_manifest_ignored`, `update_refused_while_printer_active`, `install_when_idle_waits_then_runs_once`, `no_check_when_daily_check_off`, `server_stopped_cleanly_before_install`.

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
- `tools/release` tests (`just release-check`): `latest.json` matches the Tauri format and its signature verifies (against a signature made by `tauri signer`), the version files agree, a tag that does not match them is refused, `just release` bumps every file and refuses what it should, the changelog section is extracted, the notices list what ships (the workers' packages with versions and licences, Open CASCADE's paragraph and LGPL text, Qhull's COPYING and source line, CCTag's MPL-2.0, from a fixture workers folder; a package with no licence fails), the Play upload sends the right requests and never prints the key, and every action in the workflows is pinned and every job's permissions are minimal.
- An updater test in the app:
  - a manifest with a bad signature is ignored;
  - an update is refused while a simulated printer is active;
  - `Install when idle` waits and then runs once.
