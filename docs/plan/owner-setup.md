# What the owner needs to do

Only things that need the owner's accounts, money or hardware. Everything else is decided in ADRs and built by the packages. Package M0-05 adds the exact sign-up steps as each service is wired in.

## Accounts and money (needed by M0-05 and M1)

| # | What | Why | Proposed in | What to send back |
|---|---|---|---|---|
| 1 | **Fly.io** account with billing | Hosts the API and Device Hub (long-lived WebSockets) | ADR-0025 (Proposed) | Organisation name; add the deploy token as a repository secret, never in chat |
| 2 | **Neon** Postgres project (free tier for development, paid for production) | The system of record | ADR-0025 | Confirm the project exists; the connection string goes into Fly secrets |
| 3 | **Cloudflare R2** bucket | Photos, models, G-code by presigned URL | ADR-0025 | Account ID and bucket name; keys into Fly secrets |
| 4 | **Clerk** application (Auth0 as fallback) | Sign-in for the app and OAuth 2.1 for agents | ADR-0008, ADR-0025 | Publishable key and issuer URL (not secret); the secret key into Fly secrets |
| 5 | **Anthropic API** account with billing and a monthly limit | The Refab Assistant (M1-14); every conversation is model usage on Refab's bill | ADR-0021 | Confirm the limit; the key into Fly secrets |
| 6 | Later (M5): **Expo/EAS** and **Google Play** developer accounts | Building and shipping the Android app | roadmap M5 | Nothing yet |
| 7 | Later (M4): **KIRI Engine** API terms in writing for use in a paid product | Photos to mesh | licensing | The written terms |

Once 1–4 are confirmed, ADR-0025 moves from Proposed to Accepted.

## Hardware (needed by M1-03 and M1-12)

- A Windows 10/11 PC that can stay on, with the Ender 3 connected by USB.
- The Ender 3 itself, with PLA loaded and a clear bed.
- M1-03 writes `hardware-checklist-ender3.md`: capture the firmware's `M115` reply, print a 20 mm cube from a file, and an unplug test. M1-12 asks the owner to run it and records the results.

## Product decisions still open
None blocking M0. The cost model for the Assistant (default model, caps, pricing) is decided with M1-14.
