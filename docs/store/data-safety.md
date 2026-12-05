# Google Play Data safety answers

The answers for the Play Console's **App content › Data safety** form for `app.refab.mobile`, each with its reason from the code, and the points where the owner decides. Google's terms are quoted as this page understands them from the Play Console Help ("Provide information for Google Play's Data safety section"); Google's own wording at the time of filling wins, and the owner checks it then.

## How Google counts data (as understood here)
- **Collected:** user data the app transmits **off the user's device**. Data processed only on the device is not collected.
- **Shared:** user data the app transfers to a **third party** (anyone other than the developer). Google lists transfers that are not "sharing": to a service provider acting for the developer; for legal reasons; data that is anonymous; and a transfer the **user initiates** and reasonably expects, for example by choosing to send something to a service they picked.
- The form asks about the **app**, the APK on the phone. What other software sends, here the Refab app on the user's PC, is not the phone app's transmission.

## The facts in the code
- The phone opens connections only to the **user's own PC**, the address in the pairing QR code, over HTTPS with the PC's certificate pinned (`apps/mobile/modules/refab-pinned-http`; `app-socket.md`; ADR-0028). Pairing happens on the local network; there is no Refab server, no account, and no other host in the app's code.
- **Away from home, with the remote link** (`docs/specs/remote-link.md`, ADR-0055): only when the person turned on **Reach from anywhere** on the PC and the phone was paired with link keys, and only when the PC's local address does not answer, the phone (`apps/mobile/native/refab-link`) also asks public **STUN servers** (`stun.cloudflare.com`, `stun.l.google.com`) for its own public address, and reads and writes small **encrypted records in the BitTorrent Mainline DHT** (public nodes run by no one in particular), then connects **directly to the user's PC**. STUN servers and DHT nodes see the phone's public IP address and nothing else: the records are encrypted with a key only the phone and its PC hold, and everything to the PC goes over QUIC (TLS 1.3, keys swapped at pairing) with the same pinned HTTPS inside. No relay, no Refab server, nothing for the developer. `docs/privacy.md` says so. The STUN request is the bare RFC 8489 Binding request, with no attributes and no identifier of the phone or the user.
- The developer never receives anything: no analytics, crash reporting, advertising or push service is in the app (`apps/mobile/package.json`: no Firebase, Sentry or similar package; no `POST_NOTIFICATIONS`).
- **No Google SDK on the phone, and nothing sent to Google by the app** (ADR-0051): the APK carries no Google Play services and no ML Kit. `expo-camera`'s barcode and document scanners, which would link them (ML Kit reports usage and performance metrics to Google), are off in the build (`apps/mobile/app.json`, `apps/mobile/plugins/with-no-google-scanners.cjs`); the pairing QR code is read on the phone by ZXing (`apps/mobile/modules/refab-qr-scan`, Apache-2.0, no network), and each camera still is deleted once read. The `android-apk` CI job's licence check lists every Maven module in the release APK and fails on a proprietary licence, so a Google Play services or ML Kit module cannot come back unnoticed (`docs/licensing.md` item 6).
- What the phone sends to the PC: the person's chat messages, taps on cards (approve, stop, settings), photos taken for Photos → CAD (`apps/mobile/src/capture`), keys typed in human-only fields (a printer's access code, the model API key), and the phone's name given at pairing. All of it is stored on the user's PC, not with the developer.
- The **Assistant's conversation goes to the model provider the user chose** (Anthropic, an OpenAI-compatible address, or none), with the user's own key. That request is made by the **server on the user's PC** (`services/api/src/assistant`), not by the phone app. The phone only sends the message to the PC.
- The diagnostics file is made only in the Windows app (`desktop-app.md`, "Save diagnostics"); the phone cannot make one.

## The answers

### Data collection and security
| Question | Answer | Reason |
|---|---|---|
| Does your app collect or share any of the required user data types? | **No** (recommended; see "Owner decision 1") | Nothing the app sends leaves the user's own devices for the developer or any third party chosen by the developer. The only destination is the user's own PC on their local network. |
| Is all of the user data collected by your app encrypted in transit? | Not asked when the answer above is No. If asked: **Yes** | Every request to the PC, the pairing claim included, is HTTPS pinned to the certificate fingerprint in the QR code (`apps/mobile/src/pairing/join.ts`). |
| Do you provide a way for users to request that their data is deleted? | Not asked when the answer above is No. If asked: **Yes**, in the app | `Remove` on a paired phone in the Windows app, deleting projects, files and notes, and uninstalling the Windows app removes everything; nothing is held by the developer. |

With **No**, the listing shows "No data collected" and "No data shared with third parties".

### If the owner declares the conservative way instead
If the owner decides that data sent to the user's own PC counts as collected (Owner decision 1), declare these, all **collected**, **not shared**, **required** where noted, **processed ephemerally: No** (the PC stores them), purposes **App functionality** only:
- **Photos and videos › Photos** (optional): photos of a part for Photos → CAD.
- **App activity › In-app actions**: approvals, stops, settings changes, kept in the activity log on the PC.
- **App activity › Other user-generated content**: chat messages, project notes, printer names.
- **Messages › Other in-app messages**: the Assistant chat.
- **Device or other IDs**: the phone's pairing ID and credential (required).
And answer "encrypted in transit: Yes" and "users can request deletion: Yes".

## Owner decisions

**1. Is sending data to the user's own PC "collection"?** Recommended: **no**. Google's definition is transmission off the device, and its examples are about the developer's or a third party's servers. Here the receiving machine belongs to the user, is chosen by the user by scanning a code, and the developer has no access to it, which is the same situation as a NAS, router or home-server app talking to the user's own box. Uncertainty: the Help text does not discuss self-hosted servers in so many words, and a reviewer may read "off the device" literally. If Google's reviewers question it, the conservative declaration above is accurate and costs nothing but the "No data collected" badge.

**2. Is the Assistant's conversation "shared"?** Recommended: **no**, for three reasons, each enough alone as this page reads the rules: the phone app does not send it (the PC does, and only after the user configured a provider on the PC or in Settings → Assistant); the transfer is one the user starts and expects (they chose the provider and entered their own key, and the app says where the conversation goes); and with an OpenAI-compatible address on the user's own network nothing leaves the network at all. Uncertainty: Google may treat a third-party AI service as sharing no matter which device makes the call, especially as Play's AI policies tighten. If the owner wants to be conservative, declare **Messages › Other in-app messages** and **App activity › Other user-generated content** as **shared**, purpose **App functionality**, optional, with the note that the user chooses the provider. Either way, `docs/privacy.md` already says exactly where the conversation goes.

**3. Ephemeral processing.** Not applicable while nothing is declared. In the conservative declaration, nothing is ephemeral: the PC keeps the chat (for `Keep chat for` days), photos and the activity log.

## Permissions the APK declares
From the Expo prebuild of `apps/mobile/app.json` (`expo prebuild --platform android`, run for this page on 2026-12-03) and the Android manifests of the packages it uses (merged at build time). Check the release APK itself with `aapt dump permissions <apk>` before submitting; the merged list can differ.

| Permission | Declared by | Used for | Needed? |
|---|---|---|---|
| `CAMERA` | `expo-camera` | Scanning the pairing QR code (stills read on the phone by `refab-qr-scan`, then deleted), and photographing a part for Photos → CAD | **Yes.** Its prompt text in `app.json` (`cameraPermission`): "Refab uses the camera to scan the pairing code shown on your PC and, when you choose, to photograph a part for Photos → CAD." |
| `INTERNET` | the Expo template, `expo-file-system` | Every connection to the PC on the local network (Android needs it for any socket, local ones included), and the remote link's STUN, DHT and QUIC traffic | **Yes.** |
| `ACCESS_NETWORK_STATE` | `refab-link` (`apps/mobile/modules/refab-link`) | While the remote link runs, noticing that the phone changed networks so its connection moves along (`ConnectivityManager.NetworkCallback`) | **Yes.** A normal permission, granted at install; it reads no location or Wi-Fi names. |
| `SYSTEM_ALERT_WINDOW` | the Expo template | React Native's development overlay only | **No.** Removed (`blockedPermissions`). |
| `VIBRATE` | the Expo template | Nothing: the app has no vibration or haptics code | **No.** Removed (`blockedPermissions`; unblock it if haptics are added). |
| `ACTIVITY_RECOGNITION` | `expo-sensors` (its pedometer) | Nothing: the app uses only `DeviceMotion` for the capture guide (`apps/mobile/src/capture/device.ts`), which needs no permission | **No.** Removed (`blockedPermissions`): Play treats it as physical-activity data. |
| `READ_EXTERNAL_STORAGE`, `WRITE_EXTERNAL_STORAGE` | the Expo template, `expo-file-system` | — | Already removed (`blockedPermissions`). |
| `RECORD_AUDIO` | `expo-camera` | — | Already removed (`blockedPermissions`, `recordAudioAndroid: false`). |

Not declared, and why:
- **Notifications** (`POST_NOTIFICATIONS`): the phone shows events only while the app is open; there is no push service, because there is no server to push from (ADR-0028). Nothing to declare.
- **Local network**: Android has no install-time "local network" permission at this target level; the app reaches the PC with `INTERNET`. Android 16 began an opt-in "local network protection" (reaching LAN addresses behind `NEARBY_WIFI_DEVICES`) that later Android versions are expected to enforce for apps targeting them. **Owner check before each target-SDK bump:** if it is enforced for the SDK the app targets, declare `NEARBY_WIFI_DEVICES` with `usesPermissionFlags="neverForLocation"` and ask for it before pairing.
- **Location**: never used. The app does not scan Wi-Fi or Bluetooth.

The `blockedPermissions` and the camera text are in `apps/mobile/app.json`; `docs/release-checklist.md` checks them against each release's APK.
