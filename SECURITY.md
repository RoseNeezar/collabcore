# Security Policy

## Reporting a vulnerability

Please do not open a public GitHub issue for security bugs.

Report vulnerabilities privately through GitHub Security Advisories:
https://github.com/RoseNeezar/collabcore/security/advisories/new

Include reproduction steps, the affected component (`native/` or `service/`), and any relevant impact details.

## Trust model and boundaries

- **Agent chats stay local.** CollabCore connects to your local T3 Code instance and publishes card metadata (titles, goals, status, PRs, latest line) to the room, never full chat transcripts.
- **Invite links carry capabilities in the URL fragment.** Room secrets (`#<secret>`) and Stored-mode encryption keys (`&k=<key>`) stay in the fragment so they are never sent in HTTP query strings.
- **Stored, encrypted sharing.** Shared files and fetched context text in Stored mode are encrypted client-side with XChaCha20-Poly1305 using the board's 256-bit key before upload to R2. The room service never receives the encryption key.
- **Board metadata is not end-to-end encrypted.** Card titles, goals, member names, and history are stored in the room Durable Object so the server can validate ops and broadcast snapshots. Teams with stricter data residency needs should self-host (`docs/self-hosting.md`).
- **Sign-in on the hosted room.** GitHub OAuth (`read:user` scope only) verifies account identity once. The GitHub access token is discarded immediately after reading the user profile; the app stores only a Worker-signed session token in `account.json` (`0o600`), scoped per room origin.
- **Self-hosted rooms.** Operators who deploy their own room control its configuration, storage, and whether sign-in is enabled.

## Key enforcement files

- Room service HTTP, OAuth, and R2 authorization: `service/src/worker.ts`, `service/src/auth.ts`
- Durable Object validation, quotas, and idle expiry: `service/src/room.ts`, `service/src/account.ts`, `service/src/limits.ts`
- Client encryption, transport, and local `0o600` storage: `native/src/sharing.rs`, `native/src/store.rs`, `native/src/room.rs`
