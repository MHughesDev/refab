# What the owner needs to do

Only things that need the owner's accounts, money or hardware. Everything else is decided in ADRs and built by the packages.

Refab is local only (ADR-0028): one install on the user's Windows PC, no Refab cloud and no accounts. So there is **nothing to host**: no hosting, database, storage or identity accounts. The owner needs four things.

| # | What | Why | Needed by | What to send back |
|---|---|---|---|---|
| 1 | An **Anthropic API** (Claude Console) account with billing, a monthly limit and one API key | Developing and testing the Refab Assistant. In the product each user enters their own key; this key is only for development and tests | M1-14 | The workspace name and the monthly limit. Never the key |
| 2 | A **Windows code-signing certificate** | Signing the installer, so Windows SmartScreen and antivirus tools trust it | Before launch (M4) | The publisher name exactly as in the certificate, the type, and the expiry date. Never the key, the token or its PIN |
| 3 | A **Google Play developer account** | Publishing the Android app | Before launch (M4); start early, see below | The developer account name and its type (personal or organisation) |
| 4 | **The Ender 3 and the Windows PC** | Hardware tests | M1-03 and M1-12 | What the hardware checklist asks for |

## Rules for secrets
- **Never paste a secret into a chat**, an issue, a pull request, a commit or a document, including this one. Send back only the values listed above.
- The development API key goes in one of two places on your own machine:
  - a local `.env` file (copied from `.env.example`; git-ignored), as `ANTHROPIC_API_KEY`;
  - or the secure input in the Refab tray or app, when you test the real install. Refab then holds it with DPAPI.
- If a package needs the key in CI, it says why; the key then goes into the repository's **GitHub Actions secrets** (`gh secret set ANTHROPIC_API_KEY`, which prompts for the value), never into a file.
- The code-signing private key stays on its hardware token or signing service. It is never copied into the repository, CI logs or a chat.

## 1. Anthropic API (Claude Console)
1. Sign up at platform.claude.com (the Claude Console) and create the organisation.
2. Under **Billing**, add a payment method and buy starting credits. Leave auto-reload off.
3. Under **Workspaces**, create a workspace `refab-dev`. Open it, click **Spend limits** and set a **monthly limit** (and an alert below it). Development needs little; a small limit is enough.
4. Under **API keys**, select the `refab-dev` workspace and click **Create key**, named `refab-dev`. It is shown once.
5. Put it in your local `.env` as `ANTHROPIC_API_KEY=<key>` (see [Rules for secrets](#rules-for-secrets)).
6. Read Anthropic's Commercial Terms for use inside a paid product, where each user brings their own key (docs/licensing.md, policy item 5).
7. **Send back:** the workspace name and the monthly limit.

## 2. Windows code-signing certificate
Needed before launch: the M4 package builds the signed installer.
1. Choose one:
   - an **OV or EV code-signing certificate** from a certificate authority. Its private key comes on a hardware token or in the CA's cloud signing service; CAs no longer issue code-signing keys as plain files;
   - or **Microsoft's signing service** for Windows apps, if Refab's legal entity is eligible.
2. The certificate is issued to a legal name (yours, or your company's). That name is what Windows shows as the publisher. Choose it on purpose.
3. Validation takes days to weeks. Start at least a month before launch.
4. Keep the token, or the signing-service login, with you. The M4 package decides how the installer is signed in CI and asks for what it needs then.
5. **Send back:** the publisher name exactly as in the certificate, the certificate type (OV, EV or the signing service) and the expiry date.

## 3. Google Play developer account
1. Sign up in the Google Play Console with a Google account you keep for Refab, choose **personal** or **organisation**, and pay the one-time registration fee.
2. Complete identity verification. An organisation account also needs a D-U-N-S number.
3. Start early. New personal accounts must run a closed test with a minimum number of testers for a minimum time before the app can go to production. Check the current rules in the Play Console when you sign up.
4. **Send back:** the developer account name and its type.

## Local development
Developers and agents need no account. Everything runs on one machine. The model API key (item 1) is only needed to try the Assistant against the real model.

## Hardware (needed by M1-03 and M1-12)
- A Windows 10/11 PC that can stay on, with the Ender 3 connected by USB. It runs the whole Refab install (tray app, bridge and server). Its Wi-Fi or Ethernet network must be marked **Private** in Windows, and the phone must be on the same network.
- The Ender 3 itself, with PLA loaded and a clear bed.
- Install the test builds with [hardware-test-install.md](hardware-test-install.md), then run the checklist.
- M1-03 writes `hardware-checklist-ender3.md`: capture the firmware's `M115` reply, print a 20 mm cube from a file, and an unplug test. M1-12 asks the owner to run it and records the results.
- Read the checklist's **Safety first** section before every session. The printer heats to 250 °C and moves on its own:
  - stay at the printer for every step; nothing is run unattended;
  - clear the bed before anything that heats or moves;
  - know where the power switch is and keep it reachable; switching off is always allowed and always safe;
  - after the USB cable is pulled, the printer keeps its heaters on: turn them off on the printer, or switch it off.

## Product decisions still open
- How Refab is sold without accounts, for example a one-time licence or free (ADR-0028). Needed for M4.
- The Assistant's default model and default usage cap are decided with M1-14.
