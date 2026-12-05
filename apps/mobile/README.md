# @refab/mobile: the Android app

React Native with Expo (SDK 58). The phone pairs with the Refab install on the
PC by scanning the QR code in the tray, then talks to it over the local
network only (ADR-0028). It shows the printers' status, the Refab Assistant
chat with its A2UI cards (ADR-0022), and the human-only controls: Approve and
Deny, bed-clear, Cancel, Stop, the kill switch, settings and secrets. Those go
straight to the PC's API from a person's tap, never through the Assistant
(ADR-0021, `docs/specs/safety-policy.md`).

## A development build, not Expo Go

Every call to the PC goes through our own native module,
`modules/refab-pinned-http`: an OkHttp client that trusts exactly one
certificate, the one whose SHA-256 (over its DER bytes) the pairing QR code
carries. It checks no host name, because the PC is reached by its LAN address
and the pin is its identity. Away from home, `modules/refab-link` (the remote
link, ADR-0055, ADR-0056) loads a Rust library, `native/refab-link`, which the
module's Gradle task builds with cargo-ndk; the build needs the Rust Android
targets (`rustup target add aarch64-linux-android armv7-linux-androideabi
x86_64-linux-android`), `cargo install cargo-ndk --locked --version 4.1.2` and
the NDK (`ANDROID_NDK_HOME`). Its host tests: `cargo test -p refab-link-mobile`.
Expo Go cannot load custom native modules, so the app runs only as a
development build or from a prebuild:

```sh
pnpm install
pnpm --filter @refab/mobile expo:prebuild   # expo prebuild: writes android/ (git-ignored)
pnpm --filter @refab/mobile android         # expo run:android: build, install, start Metro
# or, with an existing dev build on the phone:
pnpm --filter @refab/mobile start           # expo start --dev-client
```

A test APK, as CI builds it (the `android-apk` job runs this and keeps the
file as the `refab-android-test-apk` artifact):

```sh
just mobile-apk    # apps/mobile/android/app/build/outputs/apk/release/app-release.apk
```

It is the release variant, so the JS bundle is inside and it runs without
Metro, signed with the template's debug key: install it on a test phone, never
publish it. A debug build (`assembleDebug`) loads its JS from Metro and shows
"Unable to load script" without it.

It checks the JS bundle (`bundle-modules`, below), runs `expo prebuild`, the
pinned-TLS tests and `gradlew assembleRelease`. It needs JDK 17 or later and
the Android SDK (`ANDROID_HOME`), and runs on Linux or macOS.

## Tests

```sh
pnpm --filter @refab/mobile test     # declarations for src/a2ui, tsc (app and tests), node --test
gradle -p apps/mobile/modules/refab-pinned-http/jvm-test test   # the pinned TLS client on the JVM (or apps/mobile/android/gradlew -p ...)
pnpm --filter @refab/mobile bundle-modules   # what Metro bundles; fails on a build-only package
```

The screens render under Node with `react-test-renderer` and string host
components (`testkit/render.ts`). The PC is a fake (`testkit/fake-pc.ts`) that
serves the API and the app socket over a fake pinned transport and refuses a
wrong certificate before anything is sent. The JS side of the native module
is tested against a fake module (`test/native-transport.test.ts`); the Kotlin
TLS code against a real TLS server with a self-signed certificate
(`modules/refab-pinned-http/android/src/test`).

## Layout

- `src/api/`: the REST client. `types.ts` mirrors `services/api` (built from
  the generated `@refab/protocol` types); `pending.ts` holds the routes and
  frames the server does not have yet. `client.ts` sends everything through a
  `PinnedTransport`.
- `src/pairing/`: the QR code (only private-network addresses), the claim, and
  the credential in `expo-secure-store` (this device only, never backed up).
- `src/assistant/`: the app socket: chat, A2UI cards, Assistant status, events.
- `src/status/`: the printer status strip.
- `src/ui/`: the screens. `src/native/platform.ts` is the only file under
  `src/` (outside `src/a2ui`) that imports React Native or an Expo module; the
  rest gets them injected, so it runs under Node.
- `src/a2ui/`: the A2UI renderer (M1-15).
- `src/notices/generated.ts`: the third-party notices, from
  `pnpm --filter @refab/mobile run notices`.
