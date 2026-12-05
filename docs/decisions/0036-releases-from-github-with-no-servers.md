# Releases from GitHub with no servers: the installer, in-app updates and Google Play testing

## Status
Accepted (2026-12-03). The owner's direction. Builds on ADR-0028 (local only), ADR-0030 (MIT) and ADR-0035 (the Windows app). Moves part of M4 forward: the release pipeline is built now and stays closed until everything is green.

## Context and Problem Statement
The owner wants installing Refab to be:
1. Go to the GitHub repository and click to download the installer.
2. Run it on Windows.
3. Get the phone app (Google Play, eventually).
4. Pair the phone with the PC, the home server.
5. Start using it.

Constraints:
- No accounts and no sign-in.
- No server the owner rents or runs, and no company hardware anywhere. Refab is open source and fully DIY.
- During development and testing, releases stay **closed** until every check is green. The phone app goes to the Play Store later.

How is Refab built, published and updated without a server?

## Decision Drivers
- **Zero infrastructure.** Nothing to rent, run or keep up. The owner's cost is only the one-time Play registration fee and, if chosen, code signing.
- **Trust.** People can check that a file came from this repository's CI, unchanged.
- **Safety.** An update never interrupts a print, and it is verified before it runs.
- **Simple for the user:** one file to download, one app from the store and one QR code to scan.

## Considered Options
1. **GitHub Releases for the files, the Tauri updater reading a signed manifest from the same release, and Google Play's testing tracks for the phone, all from GitHub Actions** (chosen).
2. Our own download and update server. It needs hosting, against the owner's direction.
3. The Microsoft Store and Google Play only. The Store adds review and an account, and gives no direct download for DIY users. A winget manifest that points at the GitHub file can come later and costs nothing.

## Decision Outcome
Chosen: option 1.

**Where the files live: GitHub Releases.**
- Each release is a tag `vX.Y.Z` on `main`. Its files are stored and served by GitHub for free on a public repository; each file must be under 2 GiB.
- A release holds:
  - `Refab_X.Y.Z_x64-setup.exe`: the Windows installer. It contains the whole compiled app: the Tauri app with the bridge, the `refab-api` server, and the worker runtime and engine pack as P1 adds them.
  - Its updater signature (`.sig`) and `latest.json`, the update manifest.
  - `Refab_X.Y.Z.apk`: the Android app for people who do not use Google Play.
  - `SHA256SUMS`, and the third-party notices.
- An installer is an ordinary program file. Running it copies the app into `%LOCALAPPDATA%\Programs\Refab`, adds the Start menu entry and the uninstaller, and installs WebView2 if Windows lacks it. It contacts no server of ours.
- If P1-15 measures the CUDA part of the engine pack as too large for one installer, that part becomes a separate file on the same release. The app fetches it only when an NVIDIA GPU is detected and the person agrees. It is checked against a SHA-256 built into the app before use.

**Building: GitHub Actions.**
- `release.yml` runs when a `v*` tag is pushed. Standard runners are free on a public repository.
- It first runs the whole CI (`ci.yml` as a reusable workflow) on the tagged commit, and stops if anything fails.
- It then:
  1. builds the installer, the APK and the Android App Bundle (AAB);
  2. signs the update files with the updater key;
  3. code-signs the installer when signing is configured;
  4. writes `SHA256SUMS`;
  5. records a **build provenance attestation** for each file, so anyone can check it with `gh attestation verify`.
- The release is created as a **draft**. A draft is visible only to people with write access to the repository.
- The owner publishes it by hand, one click on GitHub, once the release checklist is green. While Refab is in testing, nothing is published (see "Closed until green").

**Updates: the Tauri updater with a signed manifest, no server.**
- The Windows app reads `https://github.com/MHughesDev/refab/releases/latest/download/latest.json`.
  - That URL always points at the newest published release; drafts and pre-releases are never offered.
  - This is the "update check" already allowed by ADR-0028.
- An update is installed only if its signature verifies against the updater public key built into the app.
  - The private key is a GitHub Actions secret, held by the owner only.
  - A wrong or missing signature means no update.
- The app checks at most once a day. The check can be turned off in Settings, and `Check now` checks on request.
- It only offers the update: `Install` is a person's click, and so is `Install when idle`.
- It never installs while any printer is active (printing, paused, preparing, or a heater on), and never mid-job. The server is stopped cleanly first, and its migrations run on the next start, never mid-print (M1-06).
- The phone app updates through Google Play, or by installing a newer APK.

**Android.**
- Google Play needs a developer account. Registration is a one-time fee (owner-setup item 3), and there is no server to run.
- The pipeline uploads the AAB to Play's **internal testing** track when the Play secrets are configured. It uses the Google Play Developer API with a service-account key held as a GitHub Actions secret.
- After internal testing, the app moves to **closed testing**, then production.
  - Google currently requires a new personal developer account to run a closed test with a minimum number of testers for a minimum number of days before production; the owner checks the figures in the Play Console.
  - Promoting between tracks is the owner's click in the Play Console.
- One **app-signing key**, held by the owner and stored as a GitHub Actions secret, signs both the GitHub APK and, through Play App Signing's "use my own key" option, the Play build. A phone can then move between the two without uninstalling.
- Play needs a privacy-policy URL. `docs/privacy.md` serves for that: the data stays on the PC, and the conversation goes to the model API with the user's own key.

**No accounts: pairing is the only setup.** Nothing in a release identifies a user. After installing, the person:
1. opens Refab on the PC;
2. turns on phone access;
3. scans the QR code with the phone (ADR-0028).

That pairing is the only sync. Data stays on the PC.

**Code signing (owner's choice; the pipeline supports none or one).**
- Without signing, Windows SmartScreen says "Windows protected your PC" until the person chooses *More info → Run anyway*, and some antivirus tools are wary.
- Choices:
  - **SignPath Foundation:** free code signing for open-source projects, by application. Signing happens in their service, called from GitHub Actions; the key never reaches the repository.
  - **Microsoft's Trusted Signing:** a monthly fee, eligibility rules apply.
  - **A certificate from a certificate authority:** yearly, on a hardware token or the CA's cloud service.
- None of these is a server the owner runs. Until one is chosen, releases are unsigned and the install guide says so.

**Closed until green.**
- While Refab is in testing, every release is a draft on GitHub, and on Play goes to internal or closed testing only.
- Testers get the installer from the draft (repository collaborators) or from a CI run's artifacts, as now (`hardware-test-install.md`).
- The owner publishes the GitHub release, and promotes the Play build to production, only when everything on `docs/release-checklist.md` passes:
  - every CI job is green, and the release workflow succeeded on the tag;
  - the hardware checklist passed on the real printers, and the install guide was followed on a clean PC;
  - no known open safety issue.

### Consequences
- **Good:** Nothing to host or pay for apart from the one-time Play fee, and code signing if chosen. Downloads, update files and the manifest are served by GitHub. Anyone can rebuild or check the files.
- **Good:** Updates are signed and never interrupt a print.
- **Bad:** Unsigned installers trigger SmartScreen until signing is set up.
- **Bad:** GitHub is a dependency for downloads and update checks. A fork can point its own app at its own releases, through the build-time repository setting.
- **Bad:** The updater key and the app-signing key must never be lost: a lost updater key strands installed apps, and a lost app-signing key splits the APK from Play. `owner-setup.md` says how to back them up.
- **Changed:** the roadmap's M4 keeps signing and the Play listing. The release pipeline, updater and install page move into milestone W, built now and kept closed.

## More Information
- `docs/specs/releases.md` (new): the workflow, the files, the manifest, the updater's rules and the secrets.
- `docs/release-checklist.md` (new); `README.md` "Install"; `docs/plan/owner-setup.md` items 2, 3 and 5.
