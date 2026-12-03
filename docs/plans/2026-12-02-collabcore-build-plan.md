# CollabCore build plan

CollabCore is a shared board for developers who each run their own agents in T3 Code.
Each developer keeps their threads on their own machine. Their app pushes a small card
per thread to a shared room. Teammates see goal, progress and status, never the chat.

This plan follows the picks in `2026-12-02-collab-design-decisions.html`.
T3 Code users are the target. Other agents get no dedicated work in this plan.

## How to read this

One box is one unit of work. A box is checked only when its evidence exists.
Tests are end to end only. A phase is done when its end-to-end check passes against the real app.

## Facts measured on 2 Dec (spike)

- An outside app signs in to the running T3 Code with OAuth. Measured: connected.
- `t3_thread_list {allProjects: true}` returns every thread in one call, 48 ms. Fields include
  `status`, `title`, `link`, `pullRequests`, `parentThreadId`, `updatedAt`.
- `t3_thread_read` returns `branch`, `pendingRequestCount` and message `items` with text, 31 ms.
- The `link` field is `https://app.t3.codes/threads/<environment>/<thread>`. The same two ids
  form `t3code://threads/<environment>/<thread>`, which the desktop app handles (read in code, not run).
- Goal text is not in either call. The board owns the goal.
- Consequence: the bridge polls one list call. The live-stream spike is not needed.

## Shape

- `src/shared/board.ts` is the contract. Cards store facts. `statusOf()` derives the status.
  `applyOp()` is the one place state changes. The room and every client run the same function.
- `service/` is the room. One Cloudflare Durable Object per board. Runs locally with `wrangler dev`.
- `src/server/` is the local app server. It holds the T3 Code sign-in, polls threads, and pushes facts for the cards this member owns.
- `src/web/` is the canvas. It connects to the room for live state and to the local server for T3 Code actions.

## Phases

### Phase R. Rename

- [x] Product name is CollabCore in code, package and README. Evidence: no match for the old name under `src electron e2e`, `tsc` exit 0.
- [ ] Folder name `graph-t3` and the T3 Code project entry. Operator's call. Not done.

### Phase 0. Spike

- [x] Outside sign-in and thread read. Evidence: the measured facts above.
- [ ] Thread link opens the desktop app on the right thread. Needs one click by the operator.

### Phase 1. Two people see each other's threads

- [x] Room service accepts two clients, applies ops, broadcasts, and keeps the board across a restart.
- [x] The app joins a room from a share link that carries the room id and a secret.
- [x] The bridge pushes facts for owned cards from one `t3_thread_list` poll.
- [x] The canvas draws thread cards from the room, with drag positions shared live.
- [x] End to end: two app instances with separate data folders. A attaches a thread. B sees the card and its status. Evidence: `npm run test:room` 29 pass, `npm run test:e2e` scenario 1 pass, 2 Dec.

### Phase 2. Goal, status, tree

- [x] A card shows goal, progress, status and the latest line.
- [x] New thread from the board. Pick a parent, write the goal. The owner launches it in T3 Code with the goal as its first message.
- [x] Attach an existing T3 Code thread from a list.
- [x] Open in T3 Code uses the `t3code://` link.
- [x] Owner marks Done or Dropped. The app suggests Done when every PR is merged.
- [x] End to end: create a child card on A, launch it, and B sees it move from Not started to Working. Evidence: `npm run test:e2e` scenarios 2 and 3 pass, 2 Dec.
- [ ] Not exercised: a thread with a real PR, the "Looks finished" prompt, review state on PRs (T3 Code's list tool does not expose it).

### Phase 3. Context

- [ ] Context cards from pasted text, a link and a file. Wires to threads.
- [ ] Board tools for agents: get the wired context, report progress, raise a hand.
- [ ] Link snapshots taken by the adding member's agent.
- [ ] End to end: wire a pasted note to a thread. The agent quotes it.

### Phase 4. Sharing

- [ ] Accounts and teams. Who may write which field is enforced by the room.
- [ ] Deploy the room. Needs the operator's Cloudflare account and a go.
- [ ] Notes, raise hand, deep-dive guest link.

### Phase 5. Paid product

- [ ] Billing, limits, onboarding.

## What goes from the old code

The branch and roll-up graph, the build queue, the per-thread image board, the local `graph.json`
store and the 2-second read per node. The T3 Code client, sign-in flow and Electron shell stay.

## Risks

- The room trusts the member id a client declares until Phase 4. A share-link secret is the only gate.
- `wrangler dev` is the only place the room has run. Production behaviour is unproven until deploy.
- Statuses are as fresh as the poll. A closed laptop shows the last known facts with their age.
