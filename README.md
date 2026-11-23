# Graph T3

A node-graph canvas on top of [T3 Code](https://github.com/pingdotgg/t3code). Every node is a real T3 Code thread.

- **Branch a tangent.** Drag a node's bottom port into empty space (or select it and press `B`). This starts a new
  thread with the parent's context, so the main conversation stays on track.
- **Roll it back up.** Drop a node's port on another node (or use _Roll up into…_ in the side panel). Its latest
  answer is sent into that conversation as a new turn.
- **Discussions run in parallel, builds run one at a time.** Build nodes wait in the build lane (top right) until
  the build before them finishes, so implementation agents don't trample each other's changes.
- Live status on every node (Running / Needs you / Done / Failed / Queued #n), the transcript and a composer in the
  side panel, _Open in T3_ for the full thread, and any existing T3 thread can be added as a root.

## Run it

Requires the T3 Code app running on this machine.

```sh
npm install
npm run dev        # server on 127.0.0.1:4317, UI on http://127.0.0.1:5317
```

The first time, click **Connect T3 Code**. T3 Code shows its agent sign-in page: paste a sign-in code (from
`t3 auth pairing create`, or Settings → Sharing & access) and pick an access level. Threads Graph T3 starts can never
run with more than that level. The token is kept in `.data/auth.json` and refreshed automatically.

`npm run build && npm start` serves the built UI from the server on port 4317.

## How it talks to T3 Code

Only through T3 Code's documented MCP endpoint (`/mcp`, OAuth): `t3_thread_launch`, `t3_thread_read`,
`t3_thread_send`, `t3_thread_list`, `t3_project_list` and `orchestrator_capabilities`. The graph itself (nodes, edges,
positions, the build lane) lives in `.data/graph.json`. Removing a node only takes it off the graph; its T3 thread
stays.

## Keys

`N` new root · `B` branch the selected node · `⌘↵` submit · `Esc` close · double-click the canvas for a new root.

## Test

`npm run test:e2e` drives the real app against your real T3 Code (Graph T3 must already be connected). It starts a few
short Claude Haiku threads in T3's "No project" and takes its nodes off the graph afterwards.
