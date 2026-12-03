# The phone app ships no Google Play services and no ML Kit

## Status
Accepted (2026-12-03), work package G-10, by the orchestrator: the owner gave the orchestrator authority for decisions like this one.

## Context and Problem Statement
G-09's Android licence check (`just licenses-android`, `docs/licensing.md` item 6) found that the APK carries Google Play services and ML Kit: `com.google.android.gms:play-services-base`, `-basement`, `-tasks`, `-code-scanner` and `-mlkit-document-scanner`, `com.google.mlkit:barcode-scanning` and the other `com.google.mlkit:*` modules, and `com.google.android.odml:image`. All of them come from `expo-camera`, whose Android build links its barcode scanner (ML Kit, with Google's code scanner) and its document scanner (ML Kit's document scanner) unless they are turned off. The app used the barcode scanner for one thing: reading the pairing QR code the tray shows.

These modules are proprietary (the Android Software Development Kit License and the ML Kit Terms of Service), so they fail the licence policy (`docs/licensing.md` items 4 and 6). ML Kit also sends usage and performance metrics to Google, which breaks the promise in `docs/privacy.md` and ADR-0028 that the phone talks only to the user's own PC and that nothing leaves the user's network except what they chose.

## Decision Drivers
- Privacy (ADR-0028, `docs/privacy.md`): the phone opens connections only to the paired PC; no SDK that reports to a third party.
- Licences (`docs/licensing.md`, ADR-0030): everything in the APK is permissive; nothing proprietary or unknown.
- Pairing security stays exactly as it is: the QR payload, its fingerprint pin and one-time code (`safety-policy.md`, "Pairing a phone"; `apps/mobile/src/pairing`).
- Phones without Google Play services (de-Googled Android, some regions) should pair too.
- Small, testable code: the decoder must be testable without a phone or the Android SDK.

## Considered Options
1. **Keep `expo-camera`'s scanners** and allow the Google modules by name.
2. **Turn both scanners off and decode the QR code ourselves with ZXing core** (`com.google.zxing:core`, Apache-2.0, pure Java, no network), in a small Expo module of ours, on stills from `expo-camera`.
3. The same, with ZXing on CameraX analysis frames in our own native camera view.
4. Stills from `expo-camera`, decoded in TypeScript with an npm QR decoder (and a JPEG decoder).
5. A different camera library with a bundled open decoder.

## Decision Outcome
Chosen: option 2. The phone app ships no Google Play services and no ML Kit.
- `apps/mobile/app.json` turns off `expo-camera`'s barcode scanner (its plugin option `barcodeScannerEnabled: false`, which sets the Gradle property `expo.camera.barcode-scanner-enabled=false`) and, through our config plugin `apps/mobile/plugins/with-no-google-scanners.cjs`, its document scanner (`expo.camera.document-scanner-enabled=false`; the camera plugin has no option for it). `expo-camera` then declares those libraries `compileOnly`, so none of them is in `releaseRuntimeClasspath`; its own ProGuard rules and runtime check cover their absence.
- `apps/mobile/modules/refab-qr-scan` decodes the pairing code: the pairing screen's camera takes a small still every 0.4 s with `takePictureAsync` (no shutter sound or animation), the module decodes it with ZXing core 3.5.4 (QR only, `TRY_HARDER`, both binarizers, inverted too) and deletes the still from the app's cache folder at once. The pairing screen's behaviour, text, payload check and pin are unchanged.
- Option 1 contradicts the privacy promise and the licence policy. Option 3 would mean writing and maintaining our own camera view next to `expo-camera`'s, for a screen used once per phone. Option 4 adds two npm decoders running on the JS thread, slower on a mid-range phone. Option 5 replaces a camera the Photos → CAD capture also uses.

### Consequences
- Good: no Google SDK in the APK; the app's only network peer is the paired PC. `docs/privacy.md` and `docs/store/data-safety.md` say so.
- Good: pairing works on phones without Google Play services.
- Good: the decoder (`QrDecoder.kt`) is plain JVM code with a test on an image of a real pairing code (`pairing_scan_decodes_a_refab_qr`), run without the Android SDK.
- Bad: scanning stills is slower than ML Kit's frame analysis: a code is read a fraction of a second to about a second after it is in view, depending on the phone. Not measured on a device yet.
- Bad: `expo-camera`'s `scanFromURLAsync`, `onBarcodeScanned` and `scanDocumentAsync` must not be used in the app; they would fail at run time. A future need for them comes back here.
- Neutral: ZXing core adds about 0.5 MB to the APK before R8.

## More Information
- `apps/mobile/modules/refab-qr-scan` (the module, its JVM test and the fixture), `apps/mobile/src/pairing/scan.ts` (the scan loop), `apps/mobile/src/native/platform.ts` (the camera).
- `.github/license-allowlists/check_licenses.py` (`gradle`) and `docs/licensing.md` item 6.
- `docs/specs/app-ui.md`, "Pairing screen".
