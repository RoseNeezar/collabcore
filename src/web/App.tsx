import {
  Background,
  BackgroundVariant,
  Controls,
  MiniMap,
  ReactFlow,
  useReactFlow,
  type Edge,
  type NodeChangeset,
  type OnConnectEnd,
} from "@xyflow/react";
import { useCallback, useEffect, useMemo, useState } from "react";
import type { LiveNode, Snapshot } from "../shared/types";
import { api } from "./api";
import { Composer, type ComposerTarget } from "./Composer";
import { Inspector } from "./Inspector";
import { layout } from "./layout";
import { NodeCard, statusText, type CardNode } from "./NodeCard";

const nodeTypes = { card: NodeCard };
const CARD_W = 280;

export function App() {
  const [snap, setSnap] = useState<Snapshot | null>(null);
  const [nodes, setNodes] = useState<CardNode[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [composer, setComposer] = useState<ComposerTarget | null>(null);
  const [queueOpen, setQueueOpen] = useState(false);
  const [toast, setToast] = useState<{ msg: string; error?: boolean } | null>(null);
  const flow = useReactFlow();

  // Live snapshot from the server.
  useEffect(() => {
    let es: EventSource;
    let heard = Date.now();
    const open = () => {
      es = new EventSource("/api/events");
      es.onmessage = (e) => {
        heard = Date.now();
        setSnap(JSON.parse(e.data));
      };
      es.addEventListener("ping", () => (heard = Date.now()));
    };
    open();
    // The server pings every 10s; silence means the stream died without closing.
    const watchdog = setInterval(() => {
      if (Date.now() - heard > 25_000) {
        es.close();
        heard = Date.now();
        open();
      }
    }, 5_000);
    return () => {
      clearInterval(watchdog);
      es.close();
    };
  }, []);

  useEffect(() => {
    if (!toast) return;
    const t = setTimeout(() => setToast(null), toast.error ? 6000 : 3000);
    return () => clearTimeout(t);
  }, [toast]);

  const showError = useCallback((msg: string) => setToast({ msg, error: true }), []);
  const live = snap?.nodes ?? [];
  const byId = useMemo(() => new Map(live.map((n) => [n.id, n])), [live]);
  const selected = selectedId ? byId.get(selectedId) : undefined;

  // Rebuild flow nodes from the snapshot, keeping React Flow's own measurements.
  useEffect(() => {
    const pos = layout(live);
    setNodes((prev) => {
      const old = new Map(prev.map((n) => [n.id, n]));
      return live.map((n) => {
        const o = old.get(n.id);
        return {
          ...(o ?? {}),
          id: n.id,
          type: "card",
          position: o?.dragging ? o.position : pos.get(n.id)!,
          data: { live: n },
          selected: n.id === selectedId,
        } as CardNode;
      });
    });
  }, [snap, selectedId]);

  const edges = useMemo<Edge[]>(
    () =>
      (snap?.edges ?? []).map((e) => ({
        id: e.id,
        source: e.from,
        target: e.to,
        className: e.type === "rollup" ? "edge-rollup" : `edge-branch s-${byId.get(e.to)?.status ?? "idle"}`,
        animated: e.type === "rollup",
      })),
    [snap, byId],
  );

  const onNodesChange = useCallback((changes: NodeChangeset<CardNode>) => {
    setNodes((ns) => changes.applyTo(ns));
    for (const c of changes.getByType("select")) if (c.selected) setSelectedId(c.id);
  }, []);

  const onNodeDragStop = useCallback((_: unknown, node: CardNode) => {
    api.move(node.id, node.position).catch(() => {});
    setSnap((s) =>
      s ? { ...s, nodes: s.nodes.map((n) => (n.id === node.id ? { ...n, position: node.position } : n)) } : s,
    );
  }, []);

  // Drag a node's output onto another node: roll its answer up into that conversation.
  const onConnect = useCallback(
    (c: { source: string; target: string }) => {
      const from = byId.get(c.source);
      const to = byId.get(c.target);
      if (!from || !to) return;
      api.rollUp(from.id, to.id).then(
        () => setToast({ msg: `Rolled "${from.title}" up into "${to.title}"` }),
        (e) => showError(e.message),
      );
    },
    [byId, showError],
  );

  // Drag a node's output into empty space: branch a tangent at that spot.
  const onConnectEnd: OnConnectEnd = useCallback(
    (event, state) => {
      if (state.isValid || !state.fromNode || state.fromHandle?.type !== "source") return;
      const parent = byId.get(state.fromNode.id);
      if (!parent?.threadId) return;
      const pt = "changedTouches" in event ? event.changedTouches[0] : event;
      const p = flow.screenToFlowPosition({ x: pt.clientX, y: pt.clientY });
      setComposer({ type: "branch", parent, position: { x: p.x - CARD_W / 2, y: p.y } });
    },
    [byId, flow],
  );

  const onPaneClick = useCallback(
    (e: React.MouseEvent) => {
      if (e.detail === 2) {
        const p = flow.screenToFlowPosition({ x: e.clientX, y: e.clientY });
        setComposer({ type: "root", position: { x: p.x - CARD_W / 2, y: p.y - 40 } });
      } else setSelectedId(null);
    },
    [flow],
  );

  // Keyboard: N new root, B branch selected, Esc close.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const el = e.target as HTMLElement;
      if (el.closest("input, textarea, select") || e.metaKey || e.ctrlKey || e.altKey) return;
      if (e.key === "Escape") {
        setComposer(null);
        setQueueOpen(false);
        setSelectedId(null);
      }
      if (composer || snap?.connection.state !== "connected") return;
      if (e.key === "n") {
        e.preventDefault();
        setComposer({ type: "root" });
      }
      if (e.key === "b" && selected?.threadId) {
        e.preventDefault();
        setComposer({ type: "branch", parent: selected });
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [composer, selected, snap?.connection.state]);

  const focus = (id: string) => {
    setSelectedId(id);
    const n = nodes.find((x) => x.id === id);
    if (n) flow.setCenter(n.position.x + CARD_W / 2, n.position.y + 80, { zoom: 1, duration: 300 });
  };

  const builds = live.filter((n) => n.kind === "build" && ["queued", "starting", "running", "needs-you"].includes(n.status));
  const lane = [...builds].sort((a, b) => (a.queuePosition ?? 0) - (b.queuePosition ?? 0));
  const running = live.filter((n) => n.status === "running").length;
  const needsYou = live.filter((n) => n.status === "needs-you").length;
  const conn = snap?.connection;

  return (
    <div className="app">
      <header className="topbar">
        <div className="brand">
          <span className="logo" aria-hidden />
          Graph T3
        </div>
        <div className="stats">
          <span className={`conn c-${conn?.state ?? "offline"}`} title={conn?.state === "offline" ? conn.error : undefined}>
            <i className="dot" />
            {conn?.state === "connected" ? "T3 Code" : conn?.state === "needs-auth" ? "Not connected" : "T3 Code offline"}
          </span>
          {running ? <span className="stat">{running} running</span> : null}
          {needsYou ? <span className="stat warn">{needsYou} need you</span> : null}
        </div>
        <div className="top-actions">
          <div className="queue-wrap">
            <button className={`queue-btn ${queueOpen ? "on" : ""}`} onClick={() => setQueueOpen((o) => !o)} data-testid="queue-button">
              Build lane {builds.length ? <span className="badge">{builds.length}</span> : null}
            </button>
            {queueOpen ? (
              <div className="queue-pop" role="dialog" aria-label="Build lane">
                <div className="queue-title">Build lane · one at a time</div>
                {lane.length === 0 ? <div className="muted pad">Nothing building or queued.</div> : null}
                {lane.map((n) => (
                  <div key={n.id} className={`queue-row s-${n.status}`}>
                    <button className="link" onClick={() => focus(n.id)}>
                      <i className="dot" /> {n.title}
                    </button>
                    <span className="muted">{statusText(n)}</span>
                    {n.status === "queued" ? (
                      <button className="ghost small" onClick={() => api.remove(n.id).catch((e) => showError(e.message))}>
                        Cancel
                      </button>
                    ) : null}
                  </div>
                ))}
              </div>
            ) : null}
          </div>
          <button className="primary" disabled={conn?.state !== "connected"} onClick={() => setComposer({ type: "root" })}>
            New root <kbd>N</kbd>
          </button>
        </div>
      </header>

      <main className="stage">
        <ReactFlow<CardNode, Edge>
          nodes={nodes}
          edges={edges}
          nodeTypes={nodeTypes}
          onNodesChange={onNodesChange}
          onNodeDragStop={onNodeDragStop}
          onConnect={onConnect}
          onConnectEnd={onConnectEnd}
          onPaneClick={onPaneClick}
          zoomOnDoubleClick={false}
          fitView
          fitViewOptions={{ maxZoom: 1, padding: 0.3 }}
          minZoom={0.2}
          forceColorMode="dark"
          deleteKeyCode={null}
        >
          <Background variant={BackgroundVariant.Dots} gap={22} size={1.2} />
          <Controls showInteractive={false} position="bottom-left" />
          <MiniMap pannable zoomable position="bottom-right" nodeClassName={(n) => `mm s-${(n.data as { live: LiveNode }).live.status}`} />
        </ReactFlow>

        {snap && conn?.state === "connected" && live.length === 0 ? (
          <div className="empty">
            <h1>Every tangent gets its own branch.</h1>
            <p>
              Start a root conversation, then drag from a node's bottom port into empty space to branch off a tangent.
              Drop that port on another node to roll the result back up.
            </p>
            <button className="primary" onClick={() => setComposer({ type: "root" })}>
              Start a root <kbd>N</kbd>
            </button>
            <p className="muted small">or double-click anywhere on the canvas</p>
          </div>
        ) : null}

        {conn && conn.state !== "connected" ? (
          <div className="scrim solid">
            <div className="connect">
              <span className="logo big" aria-hidden />
              {conn.state === "needs-auth" ? (
                <>
                  <h1>Connect to T3 Code</h1>
                  <p>Graph T3 drives your T3 Code threads over its MCP connection. Approve it once in T3 Code.</p>
                  <a className="btn primary" href={conn.authUrl}>
                    Connect T3 Code
                  </a>
                </>
              ) : (
                <>
                  <h1>T3 Code isn't reachable</h1>
                  <p>Open the T3 Code app, then try again.</p>
                  <p className="muted small">{conn.error}</p>
                  <button className="primary" onClick={() => api.connect().catch(() => {})}>
                    Try again
                  </button>
                </>
              )}
            </div>
          </div>
        ) : null}
      </main>

      {selected ? (
        <Inspector
          key={selected.id}
          node={selected}
          nodes={live}
          onClose={() => setSelectedId(null)}
          onBranch={() => setComposer({ type: "branch", parent: selected })}
          onError={showError}
          onToast={(msg) => setToast({ msg })}
        />
      ) : null}

      {composer && snap ? (
        <Composer
          target={composer}
          projects={snap.projects}
          models={snap.models}
          onClose={() => setComposer(null)}
          onError={showError}
          onCreated={(id) => setSelectedId(id)}
        />
      ) : null}

      {toast ? (
        <div className={`toast ${toast.error ? "is-error" : ""}`} role="status">
          {toast.msg}
        </div>
      ) : null}
    </div>
  );
}
