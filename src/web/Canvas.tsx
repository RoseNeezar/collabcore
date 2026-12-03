import {
  Background,
  BackgroundVariant,
  Controls,
  Handle,
  MarkerType,
  Position,
  ReactFlow,
  useReactFlow,
  type Edge,
  type Node,
  type NodeChangeset,
  type NodeProps,
} from "@xyflow/react";
import { memo, useCallback, useEffect, useMemo, useState } from "react";
import { progressOf, STATUS_LABEL, statusOf, type Board, type Member, type Op, type ThreadCard } from "../shared/board";
import { ago } from "./api";

type CardData = { card: ThreadCard; owner: Member | undefined; mine: boolean; now: number };
type CardNode = Node<CardData, "thread">;

export const initial = (name: string | undefined) => (name?.trim()[0] ?? "?").toUpperCase();

const ThreadNode = memo(({ data: { card, owner, mine, now } }: NodeProps<CardNode>) => {
  const status = statusOf(card);
  const progress = progressOf(card);
  const latest = card.facts?.latest;
  return (
    <div className={`card s-${status}${mine ? " mine" : ""}${card.closed ? " closed" : ""}`} data-testid="card" data-title={card.title}>
      <Handle type="target" position={Position.Top} isConnectable={false} className="port" />
      <header>
        <span className="avatar" style={{ background: owner?.color ?? "#888" }} aria-hidden>
          {initial(owner?.name)}
        </span>
        <span className="title">{card.title}</span>
        <span className="status" data-testid="card-status">
          {STATUS_LABEL[status]}
        </span>
      </header>
      {card.goal ? <p className="goal">{card.goal}</p> : null}
      {latest ? (
        <p className="latest" data-testid="card-latest">
          <span>{latest.text}</span>
        </p>
      ) : null}
      <footer>
        <span data-testid="card-owner">{owner?.name ?? "Someone"}</span>
        {progress ? <span>{progress}</span> : null}
        {latest ? <span className="age">{ago(latest.at, now)}</span> : null}
      </footer>
      <Handle type="source" position={Position.Bottom} isConnectable={false} className="port" />
    </div>
  );
});

const nodeTypes = { thread: ThreadNode };

export function Canvas(props: {
  board: Board;
  meId: string;
  selectedId: string | null;
  now: number;
  send: (op: Op, optimistic?: boolean) => void;
  onSelect: (id: string | null) => void;
}) {
  const { board, meId, selectedId, now, send, onSelect } = props;
  const cards = useMemo(() => Object.values(board.cards).filter((c): c is ThreadCard => c.kind === "thread"), [board]);
  const [nodes, setNodes] = useState<CardNode[]>([]);

  // The side panel covers the right of the canvas, so bring the chosen card into the part still visible.
  const flow = useReactFlow();
  useEffect(() => {
    const node = selectedId ? flow.getNode(selectedId) : undefined;
    if (!node) return;
    const zoom = flow.getZoom();
    const panel = Math.min(440, window.innerWidth * 0.45);
    const width = node.measured?.width ?? 260;
    const height = node.measured?.height ?? 160;
    flow.setCenter(node.position.x + width / 2 + panel / 2 / zoom, node.position.y + height / 2, { zoom, duration: 200 });
  }, [selectedId, flow]);

  // The board is the truth; a node being dragged keeps its local position until it is dropped.
  useEffect(() => {
    setNodes((prev) => {
      const old = new Map(prev.map((n) => [n.id, n]));
      return cards.map((card) => {
        const o = old.get(card.id);
        return {
          ...o,
          id: card.id,
          type: "thread" as const,
          position: o?.dragging ? o.position : { x: card.x, y: card.y },
          data: { card, owner: board.members[card.ownerId], mine: card.ownerId === meId, now },
          selected: card.id === selectedId,
        };
      });
    });
  }, [cards, board.members, meId, selectedId, now]);

  const edges = useMemo<Edge[]>(
    () =>
      cards
        .filter((c) => c.parentId && board.cards[c.parentId])
        .map((c) => {
          const color = board.members[c.ownerId]?.color ?? "#888";
          return {
            id: `tree-${c.id}`,
            source: c.parentId!,
            target: c.id,
            selectable: false,
            style: { stroke: color, strokeWidth: 2.5, strokeDasharray: c.closed?.as === "dropped" ? "3 7" : undefined },
            markerEnd: { type: MarkerType.ArrowClosed, color, width: 16, height: 16 },
          };
        }),
    [cards, board],
  );

  const onNodesChange = useCallback((changes: NodeChangeset<CardNode>) => setNodes((ns) => changes.applyTo(ns)), []);

  const onNodeDragStop = useCallback(
    (_: unknown, node: CardNode) => {
      const { x, y } = node.position;
      send({ op: "card.patch", id: node.id, patch: { x: Math.round(x), y: Math.round(y), updatedAt: new Date().toISOString() } }, true);
    },
    [send],
  );

  return (
    <ReactFlow<CardNode, Edge>
      nodes={nodes}
      edges={edges}
      nodeTypes={nodeTypes}
      onNodesChange={onNodesChange}
      onNodeDragStop={onNodeDragStop}
      onNodeClick={(_, n) => onSelect(n.id)}
      onPaneClick={() => onSelect(null)}
      nodesConnectable={false}
      zoomOnDoubleClick={false}
      deleteKeyCode={null}
      fitView
      fitViewOptions={{ maxZoom: 1, padding: 0.3 }}
      minZoom={0.2}
    >
      <Background variant={BackgroundVariant.Dots} gap={22} size={1.3} color="var(--dot)" />
      <Controls showInteractive={false} position="bottom-right" />
    </ReactFlow>
  );
}
