# CollabCore

A shared board for developers who each run their own agents in [T3 Code](https://github.com/pingdotgg/t3code).

Your threads stay on your machine. CollabCore puts one card per thread on a board your team shares: its goal,
status, pull requests and the agent's latest line. Teammates see the cards update live. They never see the chat.

- **New thread.** Add a card with a title, a goal and (optionally) the card it is part of. Then launch it in T3 Code
  (the goal and its parents' goals become the first message) or attach a thread you already have.
- **Status comes from T3 Code.** Working, Needs someone, In review, Idle, or Ready to finish when every PR is merged.
  You mark a card Done or Dropped; it stays on the board.
- **Open in T3 Code** jumps to the thread in the desktop app.
- Drag cards around; everyone sees the move. The board still works when T3 Code isn't connected. You just can't
  launch or attach until it is.

## How it works

Each developer works in their own T3 Code. Every thread shows up as a card on one shared canvas, linked to the
thread it is part of. This is the design mock the app is being built towards:

![Design mock: threads as cards on a shared canvas, wired to context such as Notion, PDF, Figma and GitHub](docs/screenshots/design-mock.png)

The mock shows the full idea. Context cards (Notion, files, Figma, Slack, GitHub) and sticky notes are designed
but not built yet.

What the app does today: thread cards with owner, goal, status and the agent's latest line, in a parent and child
tree that everyone on the board sees live.

![The CollabCore app: a board with four thread cards owned by two people](docs/screenshots/app-board.png)

Select one of your own cards to edit its goal, open the thread in T3 Code, mark it done, or add a child thread.

![The CollabCore app: side panel for a selected thread with Open in T3 Code](docs/screenshots/app-thread-panel.png)

## Install

The desktop app is native (Rust and GPUI) and runs on Apple silicon Macs.

```sh
brew install --cask roseneezar/collabcore/collabcore
```

Then open CollabCore from Applications. To update, run `brew upgrade --cask collabcore`.

The app connects to a board room at `http://127.0.0.1:8787` unless `COLLABCORE_ROOM_URL` says otherwise.
Until a hosted room exists, start one locally with `npm run service:dev` (see below).

## Run the web client from source

Needs Node 22 and, for launching and status, T3 Code running on this machine.

```sh
npm install
npm run service:dev          # the shared room, on http://127.0.0.1:8787
npm run build && npm start   # the app, on http://127.0.0.1:4317
```

On first run, pick a name, then **Create a board** or **Join with a link** (a teammate's **Share link**). Click
**Connect** in the top bar to sign in to T3 Code.

- `COLLABCORE_DATA`: where your name, boards and T3 Code sign-in are kept (default `./.data`).
- `COLLABCORE_SERVICE`: the room service for new boards (default `http://127.0.0.1:8787`).
- `npm run dev` runs the server with a live-reloading UI on http://127.0.0.1:5317.
- `npm run app` builds and opens the desktop app.

## Layout

- `src/shared/board.ts`: the board contract (cards, ops, `applyOp`, `statusOf`). The room and every app run it.
- `service/`: the room, one Cloudflare Durable Object per board (`wrangler dev` locally).
- `src/server/`: the local app. It holds the T3 Code sign-in, the connection to the room, and a 3-second loop that
  reads your threads and updates the cards you own.
- `src/web/`: the canvas (React + React Flow).

## Checks

```sh
npm run typecheck
npm run test:room   # the room service, against a real wrangler dev
npm run test:e2e    # two members on one board, A signed in to the real T3 Code (launches one small Haiku thread)
```

`test:e2e` starts its own room and two app servers, uses a copy of `.data/auth.json` for member A, and archives
the thread it launches.
