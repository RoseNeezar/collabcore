# CollabCore

Open-source (MIT) shared board for developers who each run their own agents in [T3 Code](https://github.com/pingdotgg/t3code).

Your threads stay on your machine. CollabCore puts one card per thread on a board your team shares: its goal, status, pull requests, and the agent's latest line. Teammates see cards update live. They never see the chat.

- **New thread.** Add a card with a title, a goal, and (optionally) a parent card. Launch it in T3 Code or attach a thread you already have.
- **Status comes from T3 Code.** Working, Needs someone, In review, Idle, or Landing when every PR is merged. You mark a card Done or Dropped; it stays on the board.
- **Context and adapters.** Attach links, local files (on a thread), or connected sources (Notion, Google Drive, Figma, Slack, GitHub) to a board or thread.
- **Asks and notes.** Ask a teammate (or anyone on the board) to look at a thread, and see what needs you in For you.
- **Open in T3 Code** jumps to the thread in the desktop app. Boards still work when T3 Code is not connected; you just cannot launch or attach until it is.

## Open-source model: hosted default + self-hosting

CollabCore is MIT-licensed open source. You can use the hosted room out of the box with a free allowance, or deploy the exact same room service to your own Cloudflare account.

### Hosted room (default)

By default, CollabCore points at the hosted room (`https://collabcore-room.rforlyffe.workers.dev`):

- **Sign-in required to create boards.** Sign in once inside the app with GitHub (`read:user` scope only). Your display name on boards comes from your verified GitHub account instead of a typed claim.
- **Joining by invite link stays effortless.** Teammates who receive an invite link can open and join a board without signing in (if they are signed in, their verified identity is used).
- **Free allowance per account** (defined in `service/src/limits.ts`):
  - **3** Stored, encrypted boards
  - **15** Direct between teammates / Not shared boards
  - **250 MB** total encrypted storage across all stored boards (up to **100 MB** per board)
- **Idle cleanup.** Abandoned boards and their stored files expire after **30 days** of inactivity. Members see an in-app warning banner **7 days** before expiry (at 23 days idle) with a **Keep active** button to reset the timer.

### Self-hosting

Anyone can run their own room on Cloudflare Workers + Durable Objects + R2:

- Follow [docs/self-hosting.md](docs/self-hosting.md) using `service/wrangler.selfhost.jsonc`.
- Sign-in, free-tier limits, and idle expiry are **off by default** for self-hosters (and can be turned on optionally).
- Point the app at your room from inside the app: click **Room** in the top-right bar (or **Use our own room** on the welcome/board picker screen), enter your Worker URL, and save. You can also set `COLLABCORE_ROOM_URL` for scripted launches.
- Each saved board remembers the room service it belongs to, so switching rooms for new boards never breaks existing saved boards.

### What is not built

- **No paid tier or billing system yet.** There is a single tier seam in `service/src/limits.ts` (`resolvePlanLimits`) where a future paid tier would raise limits, but no checkout, subscription, or payment handling exists today.
- **macOS only.** The native desktop app targets Apple silicon Macs (macOS 13+). There is no web, Linux, or Windows client.
- **Board metadata is not end-to-end encrypted.** Shared files and fetched context in **Stored, encrypted** mode are encrypted on your machine with XChaCha20-Poly1305 before upload, while card titles, goals, member names, and history live in the room Durable Object.
- **No hosted TURN relay.** Direct between teammates uses peer-to-peer WebRTC with STUN address lookup (default, custom `host:port`, or none for same-network only). Networks that block direct UDP need Stored, encrypted mode or a self-hosted setup.
- **No web dashboard for account management.** Sign-in, usage, and room switching happen inside the desktop app.

## Install

The desktop app is native (Rust and GPUI) and runs on Apple silicon Macs (macOS 13+).

```sh
brew install --cask roseneezar/collabcore/collabcore
```

Then open CollabCore from Applications. The app updates itself: every push to `master` publishes a release, the app checks for it at launch and every 6 hours, and **Restart to update** in the header installs it. The version shows next to the title. To update through Homebrew instead, run `brew upgrade --cask --greedy collabcore`.

To build from source instead (requires Rust toolchain `1.100.1`):

```sh
cargo +1.100.1 build --release --manifest-path native/Cargo.toml
```

## First run

1. **Sign in (hosted room) or pick your room.** Sign in with GitHub to create boards on the hosted room, click **Join with a link instead** if you have an invite link, or click **Use our own room** to point at your own Cloudflare Worker.
2. **Create or join a board.** Pick a board name and a content sharing mode, or paste an invite link from a teammate. Saved boards stay listed whenever you come back, even if a board is unreachable.
3. **Copy invite link.** Share the link in the top right with your team. Invite links carry the room secret (and the encryption key for Stored boards) in the URL fragment, never in query parameters.
4. **Connect T3 Code.** Click Connect in the left rail. If the `t3` command is installed, CollabCore creates a pairing link automatically and opens T3 Code's approval screen inside the app. Otherwise, paste a pairing link from T3 Code.

## Content sharing modes

Each board chooses how attached files and fetched page text are shared with teammates. You can start with **Not shared** and turn sharing on later, but once a sharing mode is set for a board it cannot be switched.

- **Not shared.** Links and titles only. Files and fetched page text stay on each person's machine.
- **Direct between teammates.** Content is sent straight from the owner's machine to a teammate while both are online, with nothing stored on a server. Choose the default lookup server, your own `host:port`, or same network only.
- **Stored, encrypted.** Content is encrypted on your machine with the board's secret key before being uploaded, so teammates can get it even when you are offline. Unsharing or deleting an item removes the stored copy immediately. This mode is off unless the room sets `STORED_MODE_ENABLED` to `"true"`; boards already stored keep working, and Direct is the default choice.

## Layout

- `native/`: the desktop app (Rust and GPUI), including `native/src/board.rs` (`apply_op`, `status_of`).
- `src/shared/board.ts`: the shared board contract (`applyOp`) run by the room service.
- `service/`: the Cloudflare Worker, SQLite Durable Objects (`BoardRoom` and `AccountLedger`), GitHub OAuth sign-in, limits (`service/src/limits.ts`), and encrypted content bucket.
- `docs/self-hosting.md`: step-by-step guide to running your own room on Cloudflare.

## Checks

```sh
npm run typecheck
npm run test:room       # room service E2E against local wrangler dev (self-host + hosted modes)
node native/e2e/run.mjs # native app E2E against real rooms and T3 Code
```

## License

[MIT](LICENSE)
