export type NodeKind = "discuss" | "build";

/** A node is one T3 Code thread placed on the graph. The graph itself lives only in Graph T3. */
export type GraphNode = {
  id: string;
  kind: NodeKind;
  projectId: string;
  title: string;
  prompt: string;
  /** null until launched; build nodes wait in the queue before launch. */
  threadId: string | null;
  parentId: string | null;
  createdAt: number;
  position?: { x: number; y: number };
  launchError?: string;
  modelSelection?: ModelSelection;
};

export type ModelSelection = { instanceId: string; model: string };
export type ModelOption = ModelSelection & { label: string };

export type GraphEdge = {
  id: string;
  from: string;
  to: string;
  type: "branch" | "rollup";
  createdAt: number;
};

export type Graph = { nodes: GraphNode[]; edges: GraphEdge[] };

export type NodeStatus =
  | "queued" // waiting in Graph T3's build queue (not yet a T3 thread)
  | "starting"
  | "running"
  | "needs-you"
  | "done"
  | "idle"
  | "failed"
  | "stopped"
  | "missing";

export type LiveNode = GraphNode & {
  status: NodeStatus;
  queuePosition?: number;
  link?: string;
  model?: string;
  preview?: string;
  itemCount?: number;
};

export type Connection =
  | { state: "connected" }
  | { state: "needs-auth"; authUrl: string }
  | { state: "offline"; error: string };

export type Snapshot = {
  connection: Connection;
  nodes: LiveNode[];
  edges: GraphEdge[];
  projects: { id: string; name: string }[];
  models: ModelOption[];
};

export type Message = { id: string; role: "user" | "assistant" | "system"; text: string; at?: string };
