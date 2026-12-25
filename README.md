# CollabCore

Open-source (MIT) shared board for a team that builds with coding agents. Everyone sees what is built, from which design, with which APIs, and in which thread.

![A CollabCore board: sources, the project, the screens of the design, their APIs, and the threads that build them](docs/board.png)

Your threads run on your machine, in the coding engine inside the app. CollabCore puts one card per thread on a board your team shares: its goal, status, pull requests, and the agent's latest line. Teammates see cards update live. They never see the chat.

- **One tree.** One canvas shows the sources, the main thread, the screens of the design, their APIs, and the threads that build them.
- **New thread.** Type it in the box at the bottom, or click **Start** on a screen. Your own thread opens at once. A thread for a teammate waits in their Inbox.
- **Any link works.** Paste a Notion, Google Drive, Figma, Slack or GitHub link, or drop a file. A Figma link adds its screens to the tree. CollabCore reads a page through a connected MCP server, or in your own Chrome with Claude or Codex, where you are signed in already.
- **Context goes down the tree.** A thread gets the context of every thread above it, and can add its own. Teammates get it from your machine while you are online and keep a copy. A copy that is behind says so.
- **Status comes from the agent.** Working, Needs someone, In review, Idle, or Merged when every PR is merged. You mark a thread Done or Dropped; it stays on the tree.
- **Inbox.** One list of what waits for you: asks, questions, proposals, notices, and the decisions the team made.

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
- Point the app at your room from inside the app: open **Room settings** in the menu under the board's name (or **Use our own room** on the board picker screen), enter your Worker URL, and save. You can also set `COLLABCORE_ROOM_URL` for scripted launches.
- Each saved board remembers the room service it belongs to, so switching rooms for new boards never breaks existing saved boards.

### What is not built

- **No paid tier or billing system yet.** There is a single tier seam in `service/src/limits.ts` (`resolvePlanLimits`) where a future paid tier would raise limits, but no checkout, subscription, or payment handling exists today.
- **macOS only.** The native desktop app targets Apple silicon Macs (macOS 13+). There is no web, Linux, or Windows client.
- **Board metadata is not end-to-end encrypted.** Shared files and fetched context in **Stored, encrypted** mode are encrypted on your machine with XChaCha20-Poly1305 before upload, while card titles, goals, member names, and history live in the room Durable Object.
- **Sharing needs both people online.** Direct between teammates has no server copy, so a first copy waits until the owner is online. Only the owner's machine sends it.
- **No web dashboard for account management.** Sign-in, usage, and room switching happen inside the desktop app.

## Install

The desktop app is native (Rust and GPUI) and runs on Apple silicon Macs (macOS 13+).

```sh
brew install --cask roseneezar/collabcore/collabcore
```

Then open CollabCore from Applications. The coding engine is inside the app, so there is nothing else to install. It runs the agents that you have on your Mac: sign in to Claude Code or Codex once, as usual.

The app updates itself: every push to `master` publishes a release, the app checks for it at launch and every 6 hours, and **Restart to update** installs it. To update through Homebrew instead, run `brew upgrade --cask --greedy collabcore`.

To build from source instead (requires Rust toolchain `1.100.1`):

```sh
cargo +1.100.1 build --release --manifest-path native/Cargo.toml
```

## First run

1. **Sign in (hosted room) or pick your room.** Sign in with GitHub to create boards on the hosted room, click **Join with a link instead** if you have an invite link, or click **Use our own room** to point at your own Cloudflare Worker.
2. **Create or join a board.** Type a name for the board, or paste an invite link from a teammate. Your saved boards are in the menu under the board's name.
3. **Say what the project is.** Type it in the box, or paste a link. That is the main thread.
4. **Invite your team.** **Invite** in the top right copies the link. Invite links carry the room secret (and the encryption key for Stored boards) in the URL fragment, never in query parameters.

## Content sharing modes

A new board is **Direct between teammates**. The other modes are for older boards, and for rooms that turn Stored on.

- **Not shared.** Links and titles only. Files and fetched page text stay on each person's machine.
- **Direct between teammates.** Content is sent straight from the owner's machine to a teammate while both are online, with nothing stored on a server. When a network blocks the direct path for 3 seconds, the same encrypted packets go through the room. The room can't read them and keeps nothing. A board set to same network only never does this. Choose the default lookup server, your own `host:port`, or same network only.
- **Stored, encrypted.** Content is encrypted on your machine with the board's secret key before being uploaded, so teammates can get it even when you are offline. Unsharing or deleting an item removes the stored copy immediately. This mode is off unless the room sets `STORED_MODE_ENABLED` to `"true"`; boards already stored keep working, and Direct is the default choice.

## Layout

- `native/`: the desktop app (Rust and GPUI), including `native/src/board.rs` (`apply_op`, `status_of`).
- `src/shared/board.ts`: the shared board contract (`applyOp`) run by the room service.
- `native/engine.lock`: the version and the checksum of the coding engine that the app bundles.
- `service/`: the Cloudflare Worker, SQLite Durable Objects (`BoardRoom` and `AccountLedger`), GitHub OAuth sign-in, limits (`service/src/limits.ts`), and encrypted content bucket.
- `docs/self-hosting.md`: step-by-step guide to running your own room on Cloudflare.

## Checks

```sh
npm run typecheck
npm run test:room       # room service E2E against local wrangler dev (self-host + hosted modes)
node native/e2e/run.mjs # native app E2E against real rooms and the real engine
```

## Credits

The coding engine is [collabcore-engine](https://github.com/RoseNeezar/collabcore-engine), our fork of [T3 Code](https://github.com/pingdotgg/t3code) by T3 Tools Inc. (MIT). The threads, the agent runtime and the thread view are their work, and CollabCore builds the shared board on top of it. Thank you to the T3 Code team and its contributors.

## License

[MIT](LICENSE)
