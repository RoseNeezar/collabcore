# Self-Hosting CollabCore

You can run CollabCore's room service on your own Cloudflare account in a few minutes.

Self-hosted rooms have **sign-in, free-tier limits, and idle expiry turned off by default**, so your team can create unlimited boards without configuring an OAuth provider. You can optionally enable any of those features later.

## What you need

- A Cloudflare account (Workers Paid plan is required for SQLite Durable Objects and R2 storage beyond the free tier)
- Node.js 20+ and npm
- Wrangler authenticated with your Cloudflare account (`npx wrangler login`)

## 1. Clone and install dependencies

```sh
git clone https://github.com/RoseNeezar/collabcore.git
cd collabcore
npm install
```

## 2. Test locally first with Wrangler

`service/wrangler.selfhost.jsonc` is pre-configured for self-hosting (`AUTH_MODE: "off"`, `LIMITS_ENABLED: "false"`, `IDLE_CLEANUP_ENABLED: "false"`).

Start it locally on port `8790`:

```sh
npx wrangler dev --config service/wrangler.selfhost.jsonc --ip 127.0.0.1 --port 8790
```

Verify it is healthy and check its reported config:

```sh
curl http://127.0.0.1:8790/health
# ok

curl http://127.0.0.1:8790/config
# {"serviceVersion":2,"authRequired":false,"authProvider":"none","authConfigured":true,"limitsEnabled":false,"idleCleanupEnabled":false,...}
```

## 3. Create your R2 bucket and deploy

1. Edit `service/wrangler.selfhost.jsonc` if you want a custom Worker name or R2 bucket name.
2. Create the R2 bucket in your Cloudflare account:

```sh
npx wrangler r2 bucket create collabcore-content
```

3. Deploy the Worker and Durable Objects (`BoardRoom` and `AccountLedger`):

```sh
npx wrangler deploy --config service/wrangler.selfhost.jsonc
```

Wrangler will print your deployed URL, such as `https://collabcore-room.<your-subdomain>.workers.dev`.

## 4. Point the CollabCore app at your room

Inside the CollabCore app:

1. Click **Room** in the top-right header (or **Use our own room** on the welcome or board picker screen).
2. Select **Use our own room**.
3. Paste your Worker URL (for example `https://collabcore-room.<your-subdomain>.workers.dev` or `http://127.0.0.1:8790` for local testing).
4. Click **Save room**.

CollabCore verifies `/health` and `/config` before saving the address to `settings.json`. Existing saved boards keep using whichever room they were created on, and new boards will be created on your room.

For scripts or managed team setups, you can also set the `COLLABCORE_ROOM_URL` environment variable before launching the app (an explicit in-app room setting takes precedence over the environment variable).

## Optional: turning on sign-in, limits, or idle cleanup

To require GitHub sign-in on your own deployment (this is the same setup used by the hosted room in `service/wrangler.jsonc`):

1. In GitHub **Settings -> Developer settings -> OAuth Apps**, create one OAuth App:
   - **Homepage URL**: your Worker URL (for example `https://collabcore-room.<your-subdomain>.workers.dev`)
   - **Authorization callback URL**: `https://<your-worker-host>/auth/callback`
2. Set `AUTH_MODE` to `"github"` (and optionally `LIMITS_ENABLED: "true"`, `IDLE_CLEANUP_ENABLED: "true"`) in your Wrangler config.
3. Add the three secrets to your Worker:

```sh
npx wrangler secret put AUTH_GITHUB_CLIENT_ID --config service/wrangler.jsonc
npx wrangler secret put AUTH_GITHUB_CLIENT_SECRET --config service/wrangler.jsonc
npx wrangler secret put AUTH_SESSION_SECRET --config service/wrangler.jsonc
```

Generate `AUTH_SESSION_SECRET` with any 32+ byte random string (for example `openssl rand -base64 32`).

All free allowance numbers and idle expiry timings live in one file: `service/src/limits.ts`. You can override them without editing code via Wrangler vars (`LIMIT_FREE_STORED_BOARDS`, `LIMIT_FREE_DIRECT_BOARDS`, `LIMIT_FREE_STORAGE_BYTES`, `LIMIT_ROOM_STORAGE_BYTES`, `IDLE_WARN_SECONDS`, `IDLE_EXPIRE_SECONDS`).
