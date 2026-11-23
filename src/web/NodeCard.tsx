import { Handle, Position, type Node, type NodeProps } from "@xyflow/react";
import { memo } from "react";
import type { LiveNode, NodeStatus } from "../shared/types";

export type CardNode = Node<{ live: LiveNode }, "card">;

export const STATUS_LABEL: Record<NodeStatus, string> = {
  queued: "Queued",
  starting: "Starting",
  running: "Running",
  "needs-you": "Needs you",
  done: "Done",
  idle: "Idle",
  failed: "Failed",
  stopped: "Stopped",
  missing: "Missing",
};

export function statusText(n: LiveNode) {
  if (n.status === "queued" && n.queuePosition) return `Queued #${n.queuePosition}`;
  if (n.status === "running") return n.kind === "build" ? "Building" : "Discussing";
  return STATUS_LABEL[n.status];
}

export const NodeCard = memo(function NodeCard({ data, selected }: NodeProps<CardNode>) {
  const n = data.live;
  const body = n.launchError ?? n.preview ?? n.prompt;
  return (
    <div className={`card s-${n.status} ${selected ? "is-selected" : ""}`} data-testid="graph-node" data-title={n.title}>
      <Handle type="target" position={Position.Top} className="port port-in" />
      <div className="card-head">
        <span className={`kind k-${n.kind}`}>{n.kind === "build" ? "Build" : "Discuss"}</span>
        <span className="status" data-testid="node-status">
          <i className="dot" />
          {statusText(n)}
        </span>
      </div>
      <div className="card-title">{n.title}</div>
      {body ? <div className={`card-body ${n.launchError ? "is-error" : ""}`}>{body}</div> : null}
      <div className="card-foot">
        <span>{n.model ?? (n.threadId ? "" : n.kind === "build" ? "waits for the build lane" : "")}</span>
        {n.itemCount ? <span>{n.itemCount} items</span> : null}
      </div>
      <Handle type="source" position={Position.Bottom} className="port port-out" />
    </div>
  );
});
