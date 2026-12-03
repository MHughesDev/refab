# G-10 · No Google Play services or ML Kit in the phone app

**Milestone:** M4 gaps · **Status:** planned · **Depends on:** G-09 (the Android licence check), M1-16 (pairing by QR), P1-11 (capture)

## Goal
G-09's Android licence check found that the APK carries Google Play services and ML Kit (`play-services-base`, `-basement`, `-tasks`, `-code-scanner`, `-mlkit-barcode-scanning`, `-mlkit-document-scanner`, `com.google.mlkit:*`, `com.google.android.odml:image`), all pulled in by `expo-camera`'s barcode scanner and document scanner. They are proprietary (Android SDK License, ML Kit Terms of Service), and ML Kit sends usage and performance metrics to Google, which breaks Refab's promise that nothing leaves the user's network except what they chose (`docs/privacy.md`, ADR-0028). The orchestrator's decision, to record first in **ADR-0051** (MADR, Accepted, "the owner gave the orchestrator authority for decisions like this one"): the phone app ships no Google Play services and no ML Kit.
1. Turn off `expo-camera`'s document scanner and barcode scanner in the build (its Gradle properties `expo.camera.document-scanner-enabled=false` and `expo.camera.barcode-scanner-enabled=false`, set through the expo-camera config plugin options in `app.json` if it has them, else a small config plugin of our own in `apps/mobile/plugins/`), so none of those modules are in `releaseRuntimeClasspath`.
2. Scan the pairing QR code on the device without Google: decode camera frames with a permissive, pure decoder. Preferred: a small Kotlin module in `apps/mobile/modules/` using ZXing core (`com.google.zxing:core`, Apache-2.0, pure Java, no network) on CameraX frames or on stills; or, if simpler and fast enough on a mid-range phone, stills from `expo-camera` decoded in TypeScript with a pinned permissive decoder. Check every new dependency's licence from its registry metadata and pin it. Keep the same pairing screen behaviour and text (`app-ui.md`, pairing); a typed-code fallback if one exists stays.
3. Licence check names: teach `.github/license-allowlists/check_licenses.py`'s POM mapper the Apache-2.0 spellings `APACHE-2` and `Apache-2` (with the apache.org URL or the project's LICENSE URL), and `com.parse.bolts:bolts-tasks:1.4.0` as BSD-3-Clause through `android-reviewed.txt` or a URL mapping (its LICENSE is the 3-clause BSD text; say how you checked). Never allow a proprietary or unknown licence.
4. Update `docs/privacy.md`, `docs/store/data-safety.md` (no Google SDK on the phone; nothing sent to Google by the app), `docs/licensing.md` (Android: no Google Play services or ML Kit), `docs/specs/app-ui.md` (pairing scan as built).

## Owns (may create and change)
- apps/mobile/** (app.json, plugins/, modules/, src/native/platform.ts, the pairing screen, tests), pnpm-lock.yaml for new deps
- .github/license-allowlists/** (mapper and reviewed list), .github/workflows/ci.yml only if the Android job needs a change
- docs/decisions/0051-no-google-services-in-the-phone-app.md (new), docs/privacy.md, docs/store/**, docs/licensing.md, docs/specs/app-ui.md (pairing), docs/specs/releases.md if the APK contents are described there

## Must not touch
- services/**, apps/bridge/** (G-07 is in flight there)
- Accepted ADRs; safety and pairing security (the QR's fingerprint check and one-time code stay exactly as they are)

## Done when (proof)
- [ ] `pairing_scan_decodes_a_refab_qr` (a test image of a real pairing QR decodes to the same payload), and the existing pairing tests pass
- [ ] The CI `android-apk` job's `just licenses-android` passes with no Google Play services or ML Kit module listed (CI is the proof: no Android SDK here; say so, and give the expected module list change)
- [ ] `just check` passes
