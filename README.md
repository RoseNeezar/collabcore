# CollabCore

A shared board for developers who each run their own agents in [T3 Code](https://github.com/pingdotgg/t3code).

Your threads stay on your machine. CollabCore puts one card per thread on a board your team shares: its goal,
status, pull requests and the agent's latest line. Teammates see the cards update live. They never see the chat.

- **New thread.** Add a card with a title, a goal and (optionally) the card it is part of. Then launch it in T3 Code
  (the goal and its parents' goals become the first message) or attach a thread you already have.
- **Status comes from T3 Code.** Working, Needs someone, In review, Idle, or Landing when every PR is merged.
  You mark a card Done or Dropped; it stays on the board.
- **Context and Notion.** Attach links, local files (on a thread), or Notion pages to a board or thread.
  Connect Notion in the app to browse, search, fetch, refresh, and send page text straight to your agent.
- **Asks and notes.** Ask a teammate (or anyone on the board) to look at a thread, and see what needs you in For you.
- **Open in T3 Code** jumps to the thread in the desktop app. The board still works when T3 Code isn't connected;
  you just can't launch or attach until it is.

## Install

The desktop app is native (Rust and GPUI) and runs on Apple silicon Macs (macOS 13+).

```sh
brew install --cask roseneezar/collabcore/collabcore
```

Then open CollabCore from Applications. To update, run `brew upgrade --cask collabcore`.

To build from source instead (requires Rust toolchain `1.100.1`):

```sh
cargo +1.100.1 build --release --manifest-path native/Cargo.toml
```

## First run

1. **Enter your name.** This is how teammates see you on the board.
2. **Create or join a board.** Pick a board name and a content sharing mode, or paste an invite link from a teammate.
   Saved boards stay listed whenever you come back, even if a board is unreachable.
3. **Copy invite link.** Share the link in the top right with your team. Invite links carry the room secret (and the
   encryption key for Stored boards) in the URL fragment, never in query parameters.
4. **Connect T3 Code.** Click Connect in the left rail. If the `t3` command is installed, CollabCore creates a pairing
   link automatically and opens T3 Code's approval screen inside the app. Otherwise, paste a pairing link from T3 Code.

## Content sharing modes

Each board chooses how attached files and fetched Notion page text are shared with teammates. You can start with
**Not shared** and turn sharing on later, but once a sharing mode is set for a board it cannot be switched.

- **Not shared.** Links and titles only. Files and fetched page text stay on each person's machine.
- **Direct between teammates.** Content is sent straight from the owner's machine to a teammate while both are online,
  with nothing stored on a server. When you pick Direct, you also choose how machines find each other's network address:
  - *Use the default lookup server* (default),
  - *Use our own* (`host:port` for teams that run their own lookup server), or
  - *None, same network only* (no outside network call at all).
  Address lookup only finds your network address. No board or file content ever goes there.
- **Stored, encrypted.** Content is encrypted on your machine with the board's secret key before being uploaded, so
  teammates can get it even when you are offline. Unsharing or deleting an item removes the stored copy immediately.

## Room service

By default, CollabCore connects to the hosted live room at `https://collabcore-room.rforlyffe.workers.dev`.
Each saved board remembers the service address it was created on.

To point new boards at a local or self-hosted room instead, set `COLLABCORE_ROOM_URL`:

```sh
npm run service:dev
COLLABCORE_ROOM_URL=http://127.0.0.1:8787 open -a CollabCore
```

## Layout

- `native/`: the desktop app (Rust and GPUI), including `native/src/board.rs` (`apply_op`, `status_of`).
- `src/shared/board.ts`: the shared board contract (`applyOp`) run by the room service.
- `service/`: the Cloudflare Worker, SQLite Durable Object (`BoardRoom`), and encrypted content bucket.

## Checks

```sh
npm run typecheck
npm run test:room       # the room service, against a real wrangler dev
node native/e2e/run.mjs # the native app end-to-end against a real room and T3 Code
```
