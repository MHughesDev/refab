# What the owner needs to do

Only things that need the owner's accounts, money or hardware. Everything else is decided in ADRs and built by the packages. Local development and CI need none of these accounts: they run on the stack in `docker-compose.yml` (see [Local development](#local-development)).

## Accounts and money (needed by M0-05 and M1)

| # | What | Why | Proposed in | What to send back |
|---|---|---|---|---|
| 1 | **Fly.io** account with billing | Hosts the API and Device Hub (long-lived WebSockets) | ADR-0025 (Proposed) | Organisation slug, app name and region. The deploy token goes into the repository's Actions secret `FLY_API_TOKEN`, never in chat |
| 2 | **Neon** Postgres project, Postgres **16** (free tier for development, paid for production) | The system of record | ADR-0025 | Confirm the project exists, with its region and Postgres version. The connection strings go into Fly secrets |
| 3 | **Cloudflare R2** bucket | Photos, models, G-code by presigned URL | ADR-0025 | Account ID and bucket name (not secret). The access keys go into Fly secrets |
| 4 | **Clerk** application (Auth0 as fallback) | Sign-in for the app and OAuth 2.1 for agents | ADR-0008, ADR-0025 | Publishable key and Frontend API URL (not secret), and that the OAuth access-token format is JWT. The secret key goes into Fly secrets |
| 5 | **Anthropic API** (Claude Console) account with billing and a monthly limit | The Refab Assistant (M1-14); every conversation is model usage on Refab's bill | ADR-0021 | Workspace name and the monthly limit. The key goes into Fly secrets |
| 6 | Later (M5): **Expo/EAS** and **Google Play** developer accounts | Building and shipping the Android app | roadmap M5 | Nothing yet |
| 7 | Later (M4): **KIRI Engine** API terms in writing for use in a paid product | Photos to mesh | licensing | The written terms |

Once 1–4 are confirmed, ADR-0025 moves from Proposed to Accepted.

### Rules for secrets
- **Never paste a secret into a chat**, an issue, a pull request, a commit or a document, including this one. Send back only the values marked "not secret" above.
- Secrets go in exactly two places: **Fly secrets** (runtime values for the API) and the repository's **GitHub Actions secrets** (the deploy token). Both store them encrypted.
- Set Fly secrets from standard input so they stay out of your shell history: run `fly secrets import --stage -a <app>`, paste `NAME=value` lines, then press Ctrl-D (macOS/Linux) or Ctrl-Z then Enter (Windows). `--stage` stores them without restarting machines; the next deploy picks them up.
- Set the GitHub secret with `gh secret set FLY_API_TOKEN` (it prompts for the value) or in the repository's **Settings → Secrets and variables → Actions → New repository secret**.
- The secret names below are the ones in `.env.example`; use them exactly.

## Sign-up steps

Checked against each vendor's documentation on 2026-12-02. Dashboards move: if a label differs, look for the nearest match and tell us what changed so this page can be fixed.

Pick **one region** for everything, close to where the printers and users are, and use it for Fly, Neon and the R2 location hint (for example Fly `iad` with Neon `aws-us-east-1`, or Fly `fra` with Neon `aws-eu-central-1`).

### 1. Fly.io (hosting)
1. Sign up at fly.io and add a credit card under **Billing**.
2. Install `flyctl`: on Windows PowerShell `iwr https://fly.io/install.ps1 -useb | iex`; on macOS/Linux `curl -L https://fly.io/install.sh | sh`. Then run `fly auth login`.
3. Optional but recommended: create an organisation for Refab, `fly orgs create refab` (otherwise your `personal` org is used).
4. Create the app (app names are global, so add a suffix if `refab-api` is taken): `fly apps create refab-api --org <org>`.
5. Create a deploy token limited to that one app, with an expiry: `fly tokens create deploy -a refab-api --name github-actions -x 2160h` (90 days; Fly's default is 20 years). Copy the **whole** output, including the `FlyV1 ` prefix.
6. Store it as the repository secret `FLY_API_TOKEN` (see [Rules for secrets](#rules-for-secrets)). Put a reminder in your calendar to rotate it before it expires.
7. **Send back:** the organisation slug, the app name and the region code.

Nothing is deployed yet: the deploy configuration (`fly.toml`, including the raised connection limit for bridge sockets) comes with a later package.

### 2. Neon (Postgres)
1. Sign up at neon.com (the Console is at console.neon.tech).
2. Click **New Project**. Name it `refab`, choose the AWS region next to your Fly region, and set the Postgres version to **16** (Neon's default is now 18; v1 develops and tests against 16).
3. In the project, create a database named `refab` (or rename the default) and keep the default owner role.
4. Click **Connect** and copy two connection strings for the `refab` database: the **pooled** one (its host contains `-pooler`) and the **direct** one (turn connection pooling off). Do not send them to anyone.
5. Put them into Fly secrets: `DATABASE_URL=<pooled string>` and `DATABASE_URL_DIRECT=<direct string>` (migrations need the direct one).
6. The free plan scales to zero and is fine until launch; move to a paid plan before production traffic.
7. **Send back:** "project exists", the region and the Postgres version.

The application's own database role, with row-level security enforced (ADR-0009), is created by the API's migrations, not by hand.

### 3. Cloudflare R2 (object storage)
1. Sign up at cloudflare.com, open **R2 Object Storage** in the dashboard and enable R2 (it asks for a payment method even on the free allowance).
2. Create a bucket named `refab-files`, with the location hint matching your region. Leave **public access off**: no `r2.dev` URL and no custom domain. Presigned URLs only work on the account's S3 endpoint anyway.
3. Note your **Account ID** (shown on the R2 overview page). The S3 endpoint is `https://<account-id>.r2.cloudflarestorage.com`.
4. Go to **Manage R2 API tokens → Create Account API token**. Permission **Object Read & Write**, **Apply to specific buckets only → `refab-files`**. Create it; the **Access Key ID** and **Secret Access Key** are shown once.
5. Put them into Fly secrets: `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, plus `AWS_ENDPOINT=https://<account-id>.r2.cloudflarestorage.com`, `AWS_BUCKET_NAME=refab-files`, `AWS_REGION=auto`, `OBJECT_STORE_BACKEND=s3`.
6. No CORS policy is needed for the Android app. A browser client (later web app) will need one, added with that work.
7. **Send back:** the Account ID and the bucket name.

### 4. Clerk (identity)
1. Sign up at clerk.com and create an application named **Refab**. Choose the sign-in methods (email plus Google is a good start). This creates a **Development** instance.
2. Open **Configure → API keys** and note the **Publishable key** (`pk_test_…`), the **Frontend API URL** (this is the token issuer) and the JWKS URL shown there. Copy the **Secret key** (`sk_test_…`) but do not send it.
3. Put the secret into Fly secrets: `CLERK_SECRET_KEY=<secret key>`, and `OIDC_ISSUER_URL=<Frontend API URL>` (not secret, but the API reads it from the environment).
4. Open **OAuth applications → Settings** and check that the **access token format is JWT** (the default for applications created since January 2026). The API verifies tokens through OIDC discovery and JWKS, which needs JWTs. Leave the dynamic client registration ("Publish DCR support") toggle off for now: the MCP server package (M3) turns on what agent connectors need, and Clerk recommends Client ID Metadata Documents over DCR where clients support them.
5. A **Production** instance needs the `refab.ai` domain and DNS records; it is created before launch, not now.
6. **Send back:** the Publishable key, the Frontend API URL, and "token format is JWT".

If Clerk does not fit at sign-up (price, or a missing MCP feature), stop and tell us: Auth0 is the fallback in ADR-0025, and the code only depends on an OIDC issuer.

### 5. Anthropic API (Claude Console)
1. Sign up at platform.claude.com (the Claude Console) and create the organisation.
2. Under **Billing**, add a payment method and buy starting credits. Leave auto-reload off until usage is understood.
3. Under **Workspaces**, create a workspace `refab-prod`. Open it, click **Spend limits** and set a **monthly limit** (and an alert below it).
4. Under **API keys**, select the `refab-prod` workspace and click **Create key**, named `refab-api`. It is shown once.
5. Put it into Fly secrets: `ANTHROPIC_API_KEY=<key>`.
6. Read Anthropic's Commercial Terms for use inside a paid product (docs/licensing.md, policy item 5).
7. **Send back:** the workspace name and the monthly limit.

## Local development
Developers and agents need no account:

| Production | Local stand-in | How to start |
|---|---|---|
| Neon Postgres | Postgres 16 in Docker (`db`) | `docker compose up -d db`, then `just db-check` |
| Cloudflare R2 | Local filesystem behind `object_store` (`target/dev-objects`) | Nothing to start |
| Clerk | Development OIDC issuer in Docker (`auth`, `http://localhost:8090/refab-dev`) | `docker compose up -d auth` |
| Fly secrets | `.env` copied from `.env.example` | `cp .env.example .env` |

`just db-check` needs the `psql` client on your PATH and takes the database from `DATABASE_URL`, so it also checks a Neon branch when pointed at one.

## Hardware (needed by M1-03 and M1-12)

- A Windows 10/11 PC that can stay on, with the Ender 3 connected by USB.
- The Ender 3 itself, with PLA loaded and a clear bed.
- M1-03 writes `hardware-checklist-ender3.md`: capture the firmware's `M115` reply, print a 20 mm cube from a file, and an unplug test. M1-12 asks the owner to run it and records the results.

## Product decisions still open
None blocking M0. The cost model for the Assistant (default model, caps, pricing) is decided with M1-14.
