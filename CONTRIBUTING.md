# Contributing to CollabCore

CollabCore is open source under the [MIT License](LICENSE).

## What is welcome

- Bug fixes with a clear reproduction and end-to-end verification.
- Focused improvements to the native app (`native/`), room service (`service/`), or self-hosting documentation (`docs/self-hosting.md`).
- Open an issue first before starting a large feature or protocol change so we can agree on direction.

## Design and copy conventions

- Keep UI wording plain and concrete. Avoid protocol jargon and em/en dashes.
- Colour is reserved for people (avatars and lanes), never for status.
- Status is always a shape plus a word in the text colour.
- Never log secrets, room keys, session tokens, or invite links.
- Any Durable Object storage change must migrate existing rooms without dropping data.

## Running checks locally

Requirements: Node 20+, npm, and Rust toolchain `1.100.1` (for the macOS native app).

```sh
npm install
npm run typecheck
npm run test:room
node native/e2e/run.mjs
```

- `npm run test:room` starts a local `wrangler dev` and exercises both self-hosted and hosted room modes end-to-end.
- `node native/e2e/run.mjs` compiles and drives the real native macOS app with isolated temp data directories (`COLLABCORE_DATA`). It does not touch your personal `~/Library/Application Support/CollabCore` folder.
- Never commit secrets, `.dev.vars`, `.env`, or local build outputs.
