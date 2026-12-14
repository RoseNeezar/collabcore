# CollabCore build brief

CollabCore today shows a team's T3 Code threads as live cards on a shared board. This brief turns it into the collaboration layer that replaces "a quick call with product to get context": a driven task tree, shared context maps from Notion, Google Docs and Figma, pull-based change notices, and a checked path for proposals back up to the lead.

_Written December 13, 2026, from repo RoseNeezar/collabcore at commit cd65ac6 (December 3, 2026) and a design discussion with the project owner._

**Sections:** [Start here](#start-here) · [Problem](#the-problem-every-agent-starts-without-the-product-context) · [Today](#today-a-live-status-board-with-context-and-assignment-still-missing) · [Principles](#principles-developers-pull-contracts-are-reviewed-sources-are-always-named) · [Target design](#target-design-piece-by-piece) · [Decision ledger](#10-decision-ledger-what-is-open-what-is-settled-and-the-proof-for-each) · [What goes wrong](#11-what-else-goes-wrong-scenarios-the-ledger-must-handle) · [Ingest skill](#12-ingest-skill-the-person-who-adds-context-uses-their-own-ai) · [Gap](#gap-what-changes-where) · [Build plan](#build-plan-six-phases-each-one-a-working-board) · [Data model](#data-model-additions) · [Open questions](#open-questions-to-settle-with-the-owner)

---

## Start here

### Build the tree first, then feed it context

The board's shape is right: one main thread owned by the lead or product, child threads branching from it, one per developer or part of the work. What is missing is everything that makes the tree do work: handing branches to people, getting context down to every agent and keeping it current, getting results and questions back up, and catching collisions before merge.

#### For the agent building CollabCore

1. Read [Today](#today-a-live-status-board-with-context-and-assignment-still-missing) so you change the code that exists rather than rebuilding it.
2. Build the phases in [Build plan](#build-plan-six-phases-each-one-a-working-board) in order. Each ends in a working board and has acceptance checks.
3. The board contract lives in three places. Change all three together: `src/shared/board.ts`, `native/src/board.rs` and the op checks in `service/src/room.ts`.
4. Scope is fixed: an internal team tool, T3 Code only. Do not add support for other agents.
5. Where this brief marks something as an open question, ask the owner before building it.

#### Target flow from sources to threads and back

```
Sources        One Notion parent page with its child pages, Google Docs, Figma files
               and their comments, email threads forwarded to CollabCore's inbox
      ↓ crawl, cache raw, summarise each page or frame
Context maps   Page tree and frame list with one or two line summaries and where each came from
      ↓ refresh finds what changed
Gatekeeper     Plain script sorts each change: visual heads-up, or contract change that must be reviewed
      ↓
Board          Main thread and assigned branches, screen view regions coloured by status, decision log
      ↓ notices wait until the developer pulls
T3 Code        Each developer builds their way, fetching full pages, frames and contracts on demand
threads
      ↑ proposals, summaries and PRs
Back up        Proposals pass the gatekeeper to the lead. Finished branches post a summary and PRs
               to their parent. Overlapping PRs are flagged.
```

---

## The problem: every agent starts without the product context

A big company project, such as one where auth and admin permissions are separate parts, is split across several developers. Nobody owns all of it. Each developer runs their own agents in T3 Code, but the context those agents need lives elsewhere: specs and API contracts in Notion, notes in Google Docs, screens in Figma, and decisions in product people's heads.

Today the way to close that gap is a quick video call with product to get context, repeated by every developer and again whenever something changes. Changes to a design or spec reach people late or not at all, and a developer's question about the spec has no place to land where everyone can see the answer.

### The scattered-answers problem

On the owner's current project, Figma files are full of old comments that were never closed. Many were answered somewhere else: in a later Figma comment, in an email thread, or in a Notion page. Nobody closes the original, so no one can tell what is already answered, what is redundant, what still needs asking and what is confirmed. Today the owner works around this by hand: read from the most recent comment backwards, and treat an older open comment as closed once a newer one addresses it. CollabCore should do that work and show the result, with proof, so the open questions are in plain view.

### What CollabCore is for

T3 Code already handles threads, side chats and giving context to one agent. CollabCore is only the layer for collaboration across people: one board that shows all the work, a main thread whose context flows down to every branch, changes that reach the right branches, and questions and results that flow back up. Every thread should always know its scope, requirements, design and context, and where each came from.

---

## Today: a live status board, with context and assignment still missing

The code is small (about 1,800 lines of TypeScript plus about 2,800 lines of Rust) and well split. Keep its core idea: every change is one small op that the room and every client apply with the same function.

| Part | Where | What it does now |
|---|---|---|
| Board contract | `src/shared/board.ts` | Types for Board, Member, ThreadCard, ContextCard, NoteCard and Wire. Ops: board.rename, member.put, card.add, card.patch, card.del, wire.add, wire.del. `applyOp`, `statusOf`, `progressOf`, `threadLink`. |
| Contract, native copy | `native/src/board.rs` | The same types and `apply_op` / `status_of` in Rust for the GPUI desktop app. |
| Room service | `service/src/worker.ts`, `service/src/room.ts` | A Cloudflare Worker with one Durable Object per board. POST /rooms makes a board with a random id and secret (only its hash is stored). A WebSocket join needs the secret, then a hello with a self-chosen member. Ops are shape-checked by `parseOp`, saved one row per entity in SQLite, and broadcast. |
| Local server | `src/server/index.ts` | Hono on 127.0.0.1:4317. Saves your name and boards, signs in to T3 Code by OAuth, creates or joins rooms, and has launch and attach routes for cards you own. |
| Launch | `launchMessage()` in `src/server/index.ts` | Starts a T3 Code thread whose first message is the card's goal, then "This is part of" for each ancestor. This is the only time context passes down. |
| Bridge | `src/server/bridge.ts` | Every 3 seconds, reads your own threads and writes facts (run state, pending requests, linked PRs, the agent's latest line) onto cards you own, with a 30 second heartbeat. |
| T3 Code client | `src/server/t3.ts` | MCP client for T3 Code. Tools used: `t3_thread_list`, `t3_thread_read`, `list_thread_pull_requests`, `t3_thread_launch`, `t3_project_list`, `orchestrator_capabilities`. |
| Room client | `src/server/room.ts` | WebSocket link to the room, reconnects every 2 seconds, applies echoed ops. |
| Web UI | `src/web/App.tsx`, `Canvas.tsx`, `Panel.tsx` | React Flow canvas. Only thread cards are drawn. A new-thread dialog sets title, goal and parent. The side panel lets the owner edit, launch, attach, open in T3 Code and close. |
| Desktop app | `native/src/*.rs` | Rust and GPUI app for Apple silicon, installed with Homebrew. Has its own room link and T3 Code calls. |
| Checks | `e2e/`, `native/e2e/` | Room tests against wrangler dev, and a two-member Playwright test with a real T3 Code. |

### Limits that the target design has to fix

- **Owner is always the creator.** `ownerId: me.id` is set in the new-thread dialog, so a lead cannot plan the tree and hand branches out.
- **Context goes down once.** Only the goal text of ancestors, only at launch. Goal edits and shared decisions never reach a running thread.
- **Nothing comes back up.** Closing a card records done or dropped, with no summary to the parent.
- **No roll-up.** A parent card does not show how its children are doing.
- **Context cards, notes and wires exist only as types.** Nothing creates or draws them, and nothing feeds them to an agent.
- **No collision checks.** Two branches can change the same files and only find out at merge.
- **Trust is the share link.** Anyone with the secret can join as any member id, and the room accepts any card.patch or card.del from anyone. The owner check only runs in each person's local server.
- **No hosted room.** The room runs on `127.0.0.1:8787` by default, and the Worker only allows browser origins on localhost.
- **No repo binding.** A board can hold threads from any T3 Code project.

---

## Principles: developers pull, contracts are reviewed, sources are always named

- **Pull, not push.** Changes arrive as notices on a thread, such as "Quotation frame changed, two inputs added". The developer decides when to pull them into their agent, or skips them. Nothing is injected into a running agent without them.
- **Contracts must be reviewed.** The one exception to pull: a change to a contract (a new or removed input, field or endpoint) shows as a **must review** flag on every affected thread, front end and back end, once the lead approves it.
- **Developer autonomy.** Each developer builds however they want with their own agent. CollabCore only makes sure the thread knows its scope, requirements, design and context.
- **Provenance on everything.** Every piece of context carries its source (Notion page, Google Doc, Figma frame), when it was last read, and which decision changed it.
- **Gatekeeper before agents.** Agents never read raw change streams. A plain script checks and packages every incoming change and every proposal first, so agents and people see clean, structured items.
- **Decisions are logged.** Every proposal, reply and outcome is kept on the board, so anyone can see why the spec or design changed.

---

## Target design, piece by piece

### 1. A tree that is driven, not just drawn

- The main thread belongs to the lead or product. It holds the goal, the shared spec and the context maps for the whole project.
- Branches have a creator and an assignee. The lead can plan branches and assign them, and a developer can also create their own branch under any card they can see.
- A developer sees "assigned to you" and launches the branch in T3 Code from there. The first message carries the branch goal, its ancestors' goals, the shared spec, and the context maps that apply to its scope.
- Each parent shows a roll-up of its children, such as 3 of 5 parts done.
- When a branch closes as done, its summary and PR links are posted to the parent card, and the parent's owner can choose to send them into the parent thread.

### 2. Context maps from Notion and Google Docs

- The lead gives one Notion parent link, which may have around 50 nested child pages (specs, OpenAPI docs). A crawler walks the whole tree and caches every page raw in CollabCore. The owner has said a copy in CollabCore is fine.
- A small, cheap model writes a one or two line summary of each page.
- The context card is a map: the page tree with summaries and links. A thread fetches a full page only when it needs it.
- Refresh walks the tree again, compares last-edited times, re-summarises only the pages that changed, and notices pages that were added or deleted.
- Google Docs work the same way as Notion pages.

### 3. Figma maps

- Use the Figma REST API's file version and the page and frame tree to know when something changed.
- Export frames as images, and have a small vision model describe each one.
- The map is the frame list with descriptions and links. A thread fetches the image or node data (spacing, colours) only when it builds that screen.

### 4. Screen view

- A Figma frame can be shown as the canvas. The parent draws regions on it, such as a quotation box or an underwriting panel.
- Each region is linked to its branch and to the endpoints it needs. One page may need around 50 endpoints across its features.
- Regions are coloured by their branch's status. Clicking a region opens that developer's thread, with the frame and its contract loaded.

### 5. Change detection and routing

- A Figma refresh finds the new version and compares nodes, to tell which regions changed.
- A visual-only change, such as a rounder button, goes to that region's branch as a heads-up notice.
- A contract change, such as a new input that needs a new field or endpoint, goes to the parent as a proposal. Once approved, it goes as a must-review notice to every affected branch, front end and back end.
- Notion and Google Docs changes follow the same rule: a wording change is a heads-up, and a change to an API shape is a contract change.

### 6. Proposals and the decision log

- A branch can raise a structured proposal to its parent: what should change, why, and which region, page or contract it touches. For example, "Maybe we shouldn't have this text input".
- It lands on the parent as a small discussion. The lead or product can reply, agree or push back.
- The outcome is logged as a decision with its reasons, and approved changes flow down as notices.

### 7. Gatekeeper

- A plain script, not an agent, checks every proposal before anyone sees it: is it inside the branch's scope, does it clash with a logged decision, is it a duplicate of an open proposal.
- A proposal that fails goes back to the developer with an "are you sure?" and the reason. Only clean, packaged proposals reach the parent.
- Incoming source changes pass through the same step: sorted into heads-up or contract change, matched to regions and branches, and packaged before any agent sees them.

### 8. Collisions and merge

- The bridge already reads each branch's PRs. Add the changed file paths of each open PR, and flag any two open branches that touch the same files.
- A branch is ready to finish when its PRs are merged, as today. Done posts the summary up.

### 9. Access and hosting

- Host one room service for the company, so a teammate joins from a link with no setup.
- The room checks ownership itself: only a card's owner or assignee can change its facts, close it or launch it, and only the board owner can delete other people's cards or approve proposals.
- Members have their own identity rather than a self-chosen id behind one shared secret. Tying join to the company's sign-in is the long-term answer. See open questions.
- Keys for Notion, Google and Figma live in the room service, never in clients or threads. Model work for ingesting context runs on the AI of whoever adds that context, through the ingest skill (see section 12), so the room service holds no model key.

### 10. Decision ledger: what is open, what is settled, and the proof for each

Every question or request found in the sources becomes one ledger item: Figma comments and replies, Notion comments, and questions in email threads forwarded to CollabCore's inbox (a plain script parses each forwarded thread into messages). The ledger answers four questions at a glance: what is still open, what has been answered, what was overtaken by a later decision, and what is confirmed.

- **States.** Open, answered (a later comment, email or page answers it), superseded (a later decision makes it moot), and confirmed (a person agreed the answer stands). Closed in Figma is recorded, but an item can be answered without being closed there.
- **Newest first.** Following the owner's rule, the script orders everything by time and works backwards. A plain script gathers and orders the items. A small model then proposes links: "this email from 9 Dec answers that Figma comment from 2 Dec". If a newer item addresses only part of an older one, the older item stays open for the part that is left.
- **Proof on every item, always.** An item never shows only "unanswered". It carries: the exact quoted text, who wrote it and when, a deep link to the comment itself (the Figma comment and node link, the Notion block, or the email message), and a cropped image of the frame area it is pinned to. Anyone reading it in CollabCore can see what was asked and where, without asking the person who raised it.
- **Proof for the answer too.** An answered or superseded item shows the answer the same way (quote, author, date, link) and one line on why it was linked, such as "same field name, later date, same author".
- **Weak links are shown as weak.** A link the model is unsure of shows as "possibly answered" until someone confirms or rejects it. A confirmation is logged as a decision with who confirmed it.
- **Open questions up front.** The main card shows the count of open items and a list sorted by age. In the screen view, each region shows its open items as pins, and each branch sees the open items inside its own scope.
- **Asking with proof.** When a developer raises an open item with product or the lead, the question goes out with its proof attached automatically: the quote, the link and the frame crop.
- **Read only on the sources.** CollabCore never closes, resolves or replies to anything in Figma, Notion or email by itself. Whether to offer a "close it in Figma too" button for confirmed items is an open question.
- **Refresh.** Each refresh picks up new comments, replies and forwarded emails, and re-checks only the open and possibly-answered items against what is new.

### 11. What else goes wrong: scenarios the ledger must handle

Unclosed Figma comments are one case of a wider problem: the real state of a decision is scattered, stale or hidden. Each scenario below needs a defined behaviour and a test.

| Scenario | What goes wrong | What CollabCore does |
|---|---|---|
| Answer hidden in an attachment | The real answer is in a screenshot, PDF or image in an email or comment. Text search never finds it. | Every attachment is read by a vision model during ingest, turned into searchable text plus a short summary, linked back to the original, and added to the ledger like any other source. An answer inside a screenshot can close a Figma comment, with the screenshot as its proof. |
| Decision never written down | Settled in a Slack DM or a meeting, nowhere else. | Anyone can log a decision by hand with who decided and when. Items with no written answer stay open, so the gap is visible rather than assumed closed. |
| Comment on a deleted or redesigned frame | The comment points at a node that no longer exists or looks different. | Flag it as orphaned, keep the stored crop of what it was pinned to, and show it for a person to close or move. Never drop it silently. |
| Sources contradict each other | The PRD says one thing, a newer email says another. | Mark both as in conflict, show both quotes and links side by side, and raise it to the lead. The newest is not assumed to win when the two sources have different owners. |
| Ticket done, design not updated | A Linear ticket is closed while Figma still shows the old design, or the reverse. | Flag the mismatch on the region and the branch, with both links. |
| Ambiguous "yes" | Someone replies "yes" in a thread with several open questions. | Link it to an item only as possibly answered, list the questions it could mean, and ask a person to pick. |
| Owner left the project | Open questions belonged to someone who moved on, so nobody owns them. | Show who raised and who owns each open item. When a member leaves the board, their open items go to the lead for reassignment. |
| Duplicate or stale "final" spec | Two Notion pages both look like the final spec. | Detect near-duplicate pages during ingest, show which was edited last and which the board marks as canonical, and ask the lead to pick one. |
| Decision quietly reversed | An old answer still looks valid after a later change. | When a newer item contradicts a logged decision, mark the decision as possibly reversed and notify the branches that pulled it. |

### 12. Ingest skill: the person who adds context uses their own AI

Per the owner's decision, whoever adds a piece of context uses their own AI to break it down. CollabCore does not run one central model for ingest.

- **Ship a context-ingest skill with CollabCore.** Every agent that adds context follows the same steps, whichever model or provider runs it.
- **Fixed output format.** The skill must produce the same structured records every time: context map items (page or frame, summary, source link, edited time), ledger items with their proof, and attachment readings. The room service validates every record against the schema and rejects anything malformed, so the ledger stays consistent no matter whose model did the work.
- **Attachments.** The skill reads every screenshot, PDF and image. A cheap fast model such as Haiku handles the bulk pass, and hard items such as dense diagrams or messy handwriting go to a stronger model such as Sonnet. The output is searchable text, a short summary and a link back to the original.
- **Record who did the work.** Each record stores who ingested it, with which model, and when, as part of its provenance.
- **Plain scripts first.** Crawling, diffing and change detection stay in plain scripts. The skill only runs model steps on what the script says is new or changed.

---

## Gap: what changes where

| Target | Today | Change | Main files |
|---|---|---|---|
| Assignment | Owner is the creator | Add `assigneeId`, keep `ownerId` as creator. "Assigned to you" list. Launch and attach allowed for the assignee. | `board.ts`, `board.rs`, `room.ts` (service), `index.ts` `myCard()`, `Panel.tsx`, `App.tsx` |
| Roll-up | None | Add `rollupOf(board, card)` beside `statusOf`, shown on parent cards. | `board.ts`, `board.rs`, `Canvas.tsx` |
| Results up | Close records done or dropped only | On done, write a summary and PR list to the parent's inbox. Offer "send to parent thread". | `board.ts`, `Panel.tsx`, `index.ts` |
| Shared spec | Goal text only, at launch | Board-level spec in the main card. Included at launch with a version, with a "resend" notice when it changes. | `launchMessage()`, `board.ts` |
| Context maps | Types only | Build ContextCard into a map of sources with summaries and provenance. Crawl, cache and refresh in the room service. | `service/src/` (new crawl and cache modules), `board.ts`, `Canvas.tsx` |
| Thread pulls context | Not possible | An MCP server in CollabCore that T3 Code threads call to list maps, fetch a page or frame, read notices and send a proposal. See open questions. | New `src/server/mcp.ts` (the `@modelcontextprotocol/sdk` dependency is already there) |
| Notices | None | Per-thread inbox of heads-up and must-review items, with pulled or skipped state. | `board.ts`, `Panel.tsx`, MCP server |
| Proposals and decisions | None | Proposal and decision records, discussion on the parent card, approve or reject by the parent owner. | `board.ts`, `Panel.tsx`, service gatekeeper |
| Gatekeeper | Shape checks only in `parseOp` | Plain-code checks on proposals and incoming changes: scope, clash with decisions, duplicates, heads-up or contract. | New `service/src/gatekeeper.ts` |
| Figma and screen view | None | Frame map, frame canvas with regions linked to branches and endpoints, version diff to regions. | Service crawl modules, new `src/web/ScreenView.tsx`, `board.ts` |
| Decision ledger | None | Read Figma comments, Notion comments and forwarded email threads into ledger items. Order newest first, propose answer links with a small model, show states and proof (quote, author, date, deep link, frame crop) on every item. | New `service/src/ledger.ts` and an inbound email parser, `board.ts`, `Panel.tsx`, `ScreenView.tsx` |
| Attachments and ingest skill | None | Context-ingest skill shipped with CollabCore, run on the adding person's AI. Vision pass on every attachment. Schema check on every record in the room service. | New skill folder in the repo, new `service/src/ingest-schema.ts`, `ledger.ts` |
| Failure scenarios | None | States and flags for orphaned comments, conflicts, design and ticket mismatches, ambiguous answers, owner left, duplicate specs and reversed decisions. | `ledger.ts`, `board.ts`, `Panel.tsx` |
| Collisions | None | Read each open PR's changed files in the bridge. Flag overlaps on both cards. | `bridge.ts`, `board.ts` (`PullRequest.files`), `Canvas.tsx` |
| Access | One secret, self-chosen ids, any member can patch any card | Room-side checks per op, member identity, board owner role. | `service/src/room.ts`, `worker.ts` |
| Hosting | Local room | Deploy the Worker, allow the app's origins, set the default room URL. | `service/wrangler.jsonc`, `worker.ts` `ORIGIN`, `COLLABCORE_SERVICE` |
| Repo binding | Any project | Board stores its T3 Code project. Attach and launch list only that project's threads. | `board.ts`, `bridge.ts`, `index.ts` |

---

## Build plan: six phases, each one a working board

Each phase is small enough to ship and use on a real project before the next. Keep the TypeScript and Rust contracts in step in every phase, and extend the e2e tests as you go.

### Phase 0. Foundations (hosting and trust)

- Deploy the room service and make it the default. Allow the desktop and web app origins in `worker.ts`.
- Give each member an identity the room can check, and add a board owner role.
- Enforce ownership in `BoardRoom.webSocketMessage`: card.patch of facts, launch data or close only by owner or assignee. card.del of others' cards only by the board owner.
- Add `board.project` (the T3 Code project) and filter attach and launch by it.

**Done when:** a teammate on another machine joins from a share link with no setup. A member who is not owner, assignee or board owner gets their patch or delete refused by the room, and the e2e test proves it.

### Phase 1. A driven tree (assign, roll up, report up)

- Add `assigneeId` and an "assigned to you" view. The lead can create and assign branches.
- Add a shared spec on the main card, with a version, included in `launchMessage()`.
- Show roll-up on parents.
- On done, ask for a short summary (prefilled from the agent's latest line), post it with the PR links to the parent's inbox.

**Done when:** a lead creates a main card with a spec and three assigned branches. Each assignee launches theirs, and the first message includes branch goal, ancestors and spec. The parent shows 1 of 3 done after one branch closes, with that branch's summary and PRs on it.

### Phase 2. Context maps from Notion and Google Docs (crawl, cache, summarise)

- In the room service: crawl a Notion parent page and all its children, cache raw content, and keep last-edited times. Summaries come from the context-ingest skill run on the AI of the person adding the source, and the room checks each record against the schema.
- Ship the first version of the context-ingest skill, including the attachment reading step.
- Same for Google Docs.
- Draw the context card as a map (tree, summaries, links) and wire it to the cards it informs.
- Add the CollabCore MCP server with `list_context`, `get_page` and `get_spec`, so a thread fetches full pages only when it needs them.
- Refresh: re-walk, compare edit times, re-summarise changed pages, detect added and removed pages.

**Done when:** a Notion tree of about 50 pages becomes one map card. A thread can fetch any page through the MCP server. Editing one page and refreshing re-summarises only that page, and adding or deleting a child page shows up in the map.

### Phase 3. Notices, proposals and the gatekeeper (pull, not push)

- Per-thread inbox. Source changes become notices on the branches whose scope they touch, with pulled or skipped state.
- Sort changes into heads-up or contract change. Contract changes go to the parent as proposals.
- Branches send structured proposals (change, reason, target) through the MCP server or the panel.
- Gatekeeper checks in plain code: inside scope, clash with a logged decision, duplicate. Failures go back with the reason.
- Parent discussion, approve or reject, decision log. Approved contract changes go out as must-review notices.

**Done when:** a spec wording change reaches only the affected branches as a skippable notice. A proposal outside a branch's scope bounces back with the reason. An approved contract change shows as must review on both the front-end and back-end branches, and the decision log shows who decided and why.

### Phase 4. Figma and the screen view (regions on frames)

- Read the Figma file version and frame tree, export frames as images, describe each with a small vision model. Map card with frames, descriptions and links.
- Screen view: a frame as canvas, regions drawn by the parent, each linked to a branch and its endpoints, coloured by status, opening the thread on click.
- On a new Figma version, compare nodes, find the changed regions, and route through the Phase 3 gatekeeper: visual changes as heads-ups, new or removed inputs as contract proposals.
- MCP: `get_frame` returns the image or node data for a region on demand.
- Decision ledger: read Figma comments, Notion comments and forwarded email threads into ledger items, link answers newest first, and show every item with its proof. MCP: `list_open_items` and `get_item` so a thread can see what is unsettled in its scope.

**Done when:** a lead draws a quotation region and an underwriting region on a frame and links each to a branch. Making a button rounder in Figma sends only a heads-up to the quotation branch. Adding two inputs creates a contract proposal on the parent. An unclosed Figma comment that a later forwarded email answers shows as answered, with both quotes, both links and the reason for the link. An unanswered comment shows as open on its region, with its quote, author, date, link and frame crop. A Figma comment answered only inside a screenshot in an email shows as answered, with the screenshot as proof. Each scenario in section 11 has an e2e test.

### Phase 5. Collision warnings (before merge)

- In `bridge.ts`, read the changed file paths of each open PR, and store them on the card's PR facts.
- Flag any two open branches whose PRs touch the same files, on both cards and in both inboxes.

**Done when:** two branches with open PRs changing the same file both show a warning naming the other branch and the shared files, and the warning clears when one PR merges or closes.

---

## Data model additions

A sketch for `src/shared/board.ts`, to mirror in `native/src/board.rs` and check in `service/src/room.ts`. Names are suggestions. Keep the rule that one op changes the board and every client applies it the same way.

```ts
// Phase 0 and 1
export type Board = {
  id: string; name: string;
  ownerId: MemberId;                 // board owner, approves proposals
  project: string | null;            // the T3 Code project this board covers
  members: Record<MemberId, Member>;
  cards: Record<CardId, Card>;
  wires: Record<string, Wire>;
  proposals: Record<string, Proposal>;
  decisions: Record<string, Decision>;
  notices: Record<string, Notice>;
};

export type ThreadCard = Placed & {
  kind: "thread";
  ownerId: MemberId;                 // who created it
  assigneeId: MemberId | null;       // who builds it
  parentId: CardId | null;
  title: string; goal: string;
  spec: { text: string; version: number } | null;  // set on the main card
  scope: { regions: string[]; sources: string[] }; // what this branch covers
  t3: { environmentId: string; threadId: string } | null;
  facts: ThreadFacts | null;
  closed: { as: "done" | "dropped"; reason: string | null; summary: string | null; by: MemberId; at: string } | null;
};

// Phase 2 and 4
export type ContextCard = Placed & {
  kind: "context";
  by: MemberId;
  source: "notion" | "gdoc" | "figma";
  title: string; url: string;
  refreshedAt: string | null;
  items: ContextItem[];              // the map, not the full content
};
export type ContextItem = {
  id: string; parentId: string | null;
  title: string; url: string;
  summary: string;                   // one or two lines from a small model
  editedAt: string;                  // source's last-edited time or version
  kind: "page" | "frame";
};
export type Region = { id: string; frameId: string; x: number; y: number; w: number; h: number;
  label: string; threadId: CardId | null; endpoints: string[] };

// Phase 3
export type Notice = { id: string; to: CardId; kind: "heads-up" | "must-review";
  text: string; from: { source: string; itemId: string; decisionId?: string };
  state: "new" | "pulled" | "skipped"; at: string };
export type Proposal = { id: string; from: CardId; to: CardId; by: MemberId;
  change: string; reason: string; target: { kind: "region" | "page" | "contract"; id: string };
  state: "bounced" | "open" | "approved" | "rejected"; check: string | null;
  replies: { by: MemberId; text: string; at: string }[]; at: string };
export type Decision = { id: string; proposalId: string | null; by: MemberId;
  text: string; why: string; at: string };

// Decision ledger (Phase 4)
export type Ingested = { by: MemberId; model: string; at: string };  // on every ingested record
export type Proof = { quote: string; author: string; at: string;
  attachment?: { url: string; text: string; summary: string };  // answer found in an image or PDF
  url: string;                       // deep link to the comment, block or email
  source: "figma" | "notion" | "email";
  frameId?: string; crop?: string }; // frame and cropped image for Figma comments
export type LedgerItem = { id: string; ask: Proof;
  state: "open" | "answered" | "superseded" | "confirmed";
  flags: ("orphaned" | "conflict" | "mismatch" | "ambiguous" | "no-owner" | "duplicate" | "reversed")[];
  ownerId: MemberId | null; ingested: Ingested;
  answer: (Proof & { why: string; sure: boolean }) | null;
  regionId: string | null; scope: CardId[];
  closedInSource: boolean; decisionId: string | null };

// Phase 5
export type PullRequest = { number: number; url: string; title: string | null;
  state: "open" | "merged" | "closed";
  review: "approved" | "changes-requested" | "review-required" | null;
  files: string[] };
```

_The cached raw pages and frame images should live outside the board snapshot (for example in R2 or a separate table in the Durable Object), so that joining a board stays fast._

---

## Open questions to settle with the owner

- **How a thread pulls context.** This brief assumes CollabCore runs its own MCP server that T3 Code threads call. Check whether T3 Code can add an MCP server per thread, and whether its own MCP offers a way to post a message into an existing thread for "send to parent".
- **Running the ingest skill.** Decided: the person who adds context runs the skill on their own AI. Still open: how the skill is triggered from their own agent, and what happens on refresh when the person who added a source is offline.
- **Identity.** Company sign-in (Google Workspace or similar) versus per-member invite tokens for the first version.
- **Contract detection.** The rule that a new or removed input, field or endpoint is a contract change needs a precise definition for Figma nodes and for OpenAPI pages.
- **Refresh timing.** On demand, on a timer, or by Notion and Figma webhooks where available.
- **Closing comments at the source.** Whether CollabCore should ever offer to close a confirmed Figma comment for the person, or stay read only.
- **Cache size and retention.** How long raw copies are kept, and whether they can be cleared per board.

_The target design comes from the owner's discussion on December 13, 2026. File references and current behaviour come from reading the repo at commit cd65ac6. Suggested names, phase boundaries and the MCP approach are recommendations, not decisions yet._
