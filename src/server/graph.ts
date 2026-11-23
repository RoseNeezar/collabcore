// The graph (nodes, edges, build queue) and how it maps onto T3 Code threads.
import { randomUUID } from "node:crypto";
import type { Graph, GraphNode, LiveNode, Message, ModelSelection, NodeKind, NodeStatus } from "../shared/types.js";
import { readJson, writeJson } from "./files.js";
import type { T3 } from "./t3.js";

const GRAPH_FILE = "graph.json";
const ACTIVE: NodeStatus[] = ["starting", "running", "needs-you"];

type ThreadInfo = {
  threadId: string;
  status: string;
  title?: string;
  link?: string;
  model?: string;
  providerInstanceId?: string;
  itemCount?: number;
  runCount?: number;
  pendingRequestCount?: number;
  blockedOnThreadWait?: boolean;
};
type Item = { type: string; text?: string; itemId: string; updatedAt?: string; position: number };

export class GraphStore {
  graph: Graph = readJson<Graph>(GRAPH_FILE, { nodes: [], edges: [] });
  private live = new Map<string, { info: ThreadInfo; preview?: string; previewKey?: string }>();
  private launching = new Set<string>();
  onChange: () => void = () => {};

  constructor(private t3: T3) {
    // A discussion whose launch was cut off (server stopped mid-launch) would otherwise sit at "queued" forever.
    for (const n of this.graph.nodes)
      if (n.kind === "discuss" && !n.threadId && !n.launchError) n.launchError = "Interrupted before it started. Retry to launch it.";
  }

  save() {
    writeJson(GRAPH_FILE, this.graph);
    this.onChange();
  }

  node(id: string) {
    const n = this.graph.nodes.find((x) => x.id === id);
    if (!n) throw new Error("No such node");
    return n;
  }

  // ---------- live view ----------

  status(n: GraphNode): NodeStatus {
    if (!n.threadId) return n.launchError ? "failed" : this.launching.has(n.id) ? "starting" : "queued";
    const l = this.live.get(n.threadId);
    if (!l) return "starting";
    const s = l.info.status;
    if (s === "missing") return "missing";
    if ((l.info.pendingRequestCount ?? 0) > 0 || s === "waiting") return "needs-you";
    if (s === "running") return "running";
    if (s === "preparing" || s === "queued" || s === "starting") return "starting";
    if (s === "failed") return "failed";
    if (s === "interrupted" || s === "cancelled" || s === "rolled_back") return "stopped";
    if (s === "completed" || (s === "idle" && (l.info.runCount ?? 0) > 0)) return "done";
    return "idle";
  }

  queue(): GraphNode[] {
    return this.graph.nodes
      .filter((n) => n.kind === "build" && !n.threadId && !n.launchError)
      .sort((a, b) => a.createdAt - b.createdAt);
  }

  liveNodes(): LiveNode[] {
    const queue = this.queue();
    return this.graph.nodes.map((n) => {
      const l = n.threadId ? this.live.get(n.threadId) : undefined;
      const qi = queue.indexOf(n);
      return {
        ...n,
        title: l?.info.title || n.title,
        status: this.status(n),
        queuePosition: qi >= 0 ? qi + 1 : undefined,
        link: l?.info.link ? deepLink(l.info.link) : undefined,
        model: l?.info.model,
        preview: l?.preview,
        itemCount: l?.info.itemCount,
      };
    });
  }

  /** Refreshes every node's thread state from T3, then advances the build queue. */
  async poll() {
    let changed = false;
    await Promise.all(
      this.graph.nodes
        .filter((n) => n.threadId)
        .map(async (n) => {
          const id = n.threadId!;
          try {
            const r = await this.t3.call<{ thread: ThreadInfo; items: Item[] }>("t3_thread_read", {
              threadId: id,
              limit: 4,
              maxCharsPerItem: 600,
            });
            const last = [...(r.items ?? [])]
              .sort((a, b) => b.position - a.position)
              .find((i) => i.type === "assistant_message");
            const prev = this.live.get(id);
            const next = { info: r.thread, preview: last?.text, previewKey: last?.itemId + ":" + last?.updatedAt };
            if (
              !prev ||
              prev.info.status !== next.info.status ||
              prev.info.title !== next.info.title ||
              prev.info.pendingRequestCount !== next.info.pendingRequestCount ||
              prev.info.itemCount !== next.info.itemCount ||
              prev.previewKey !== next.previewKey
            )
              changed = true;
            this.live.set(id, next);
          } catch (err) {
            // Only T3's own answer that the thread is gone counts; transport errors keep the last known state.
            const msg = String(err);
            if (msg.includes("t3_thread_read:") && /not found|no such|unknown thread/i.test(msg)) {
              if (this.live.get(id)?.info.status !== "missing") changed = true;
              this.live.set(id, { info: { threadId: id, status: "missing" } });
            }
          }
        }),
    );
    if (changed) this.onChange();
    await this.advanceQueue();
  }

  /** Build nodes run one at a time: launch the oldest queued one when no build is active. */
  async advanceQueue() {
    if (this.launching.size) return;
    const busy = this.graph.nodes.some((n) => n.kind === "build" && n.threadId && ACTIVE.includes(this.status(n)));
    if (busy) return;
    const next = this.queue()[0];
    if (next) await this.launch(next);
  }

  // ---------- actions ----------

  private async launch(n: GraphNode) {
    if (n.threadId || this.launching.has(n.id)) return;
    this.launching.add(n.id);
    this.onChange();
    try {
      const r = await this.t3.call("t3_thread_launch", {
        projectId: n.projectId,
        title: n.title,
        message: this.launchMessage(n),
        modelSelection: this.modelFor(n),
        clientRequestId: `graph-t3:${n.id}:${Date.now()}`,
      });
      const threadId = findThreadId(r);
      if (!threadId) throw new Error("T3 did not return a thread id");
      n.threadId = threadId;
    } catch (err) {
      n.launchError = readableError(err);
    } finally {
      this.launching.delete(n.id);
      this.save();
    }
  }

  /** A node's own model, else its parent's (as picked, or as the parent thread actually runs). */
  private modelFor(n: GraphNode): ModelSelection | undefined {
    if (n.modelSelection) return n.modelSelection;
    const parent = n.parentId ? this.graph.nodes.find((x) => x.id === n.parentId) : undefined;
    if (!parent) return undefined;
    const info = parent.threadId ? this.live.get(parent.threadId)?.info : undefined;
    if (info?.providerInstanceId && info.model) return { instanceId: info.providerInstanceId, model: info.model };
    return this.modelFor(parent);
  }

  private launchMessage(n: GraphNode): string {
    if (!n.parentId) return n.prompt;
    const parent = this.node(n.parentId);
    const preview = parent.threadId ? this.live.get(parent.threadId)?.preview : undefined;
    return [
      `This thread is a branch off the conversation "${parent.title}" (T3 thread id \`${parent.threadId}\`).`,
      `Stay on this one tangent. If you need more of the parent's context, read it with t3_thread_read.`,
      preview ? `\nWhere the parent conversation currently stands:\n\n> ${preview.replace(/\n/g, "\n> ")}\n` : "",
      n.kind === "build"
        ? `This is an implementation task. Other build branches run one at a time before and after you, so keep changes focused.`
        : `This is a discussion branch: think and explore, don't change code unless asked.`,
      `\nFocus:\n\n${n.prompt}`,
      `\nWhen you're done, end with a short "Summary" section with conclusions that can be rolled back into the parent.`,
    ]
      .filter(Boolean)
      .join("\n");
  }

  async addRoot(input: { projectId: string; prompt: string; kind: NodeKind; title?: string; position?: GraphNode["position"]; modelSelection?: ModelSelection }) {
    return this.add({ ...input, parentId: null });
  }

  async branch(parentId: string, input: { prompt: string; kind: NodeKind; title?: string; modelSelection?: ModelSelection }) {
    const parent = this.node(parentId);
    if (!parent.threadId) throw new Error("The parent hasn't started yet");
    const n = await this.add({ ...input, projectId: parent.projectId, parentId });
    if (!this.graph.nodes.includes(n) || !this.graph.nodes.includes(parent)) return n; // removed while launching
    this.graph.edges.push({ id: randomUUID(), from: parentId, to: n.id, type: "branch", createdAt: Date.now() });
    this.save();
    return n;
  }

  private async add(input: {
    projectId: string;
    prompt: string;
    kind: NodeKind;
    title?: string;
    parentId: string | null;
    position?: GraphNode["position"];
    modelSelection?: ModelSelection;
  }) {
    const prompt = input.prompt.trim();
    if (!prompt) throw new Error("Write a prompt first");
    const n: GraphNode = {
      id: randomUUID(),
      kind: input.kind,
      projectId: input.projectId,
      title: input.title?.trim() || titleFrom(prompt),
      prompt,
      threadId: null,
      parentId: input.parentId,
      createdAt: Date.now(),
      position: input.position,
      modelSelection: input.modelSelection,
    };
    this.graph.nodes.push(n);
    this.save();
    if (n.kind === "discuss") await this.launch(n);
    else await this.advanceQueue();
    return n;
  }

  importThread(info: { threadId: string; projectId: string; title: string }) {
    const existing = this.graph.nodes.find((n) => n.threadId === info.threadId);
    if (existing) return existing;
    const n: GraphNode = {
      id: randomUUID(),
      kind: "discuss",
      projectId: info.projectId,
      title: info.title,
      prompt: "",
      threadId: info.threadId,
      parentId: null,
      createdAt: Date.now(),
    };
    this.graph.nodes.push(n);
    this.save();
    return n;
  }

  /** Sends the source node's latest answer into the target node's thread as a new turn. */
  async rollUp(fromId: string, toId: string) {
    if (fromId === toId) throw new Error("A node can't roll up into itself");
    const from = this.node(fromId);
    const to = this.node(toId);
    if (!from.threadId || !to.threadId) throw new Error("Both nodes need to have started");
    const messages = await this.messages(fromId);
    const answer = [...messages].reverse().find((m) => m.role === "assistant");
    if (!answer) throw new Error(`"${from.title}" has no answer to roll up yet`);
    await this.t3.call("t3_thread_send", {
      threadId: to.threadId,
      mode: "queue",
      message: `Result rolled up from the branch "${from.title}" (T3 thread id \`${from.threadId}\`):\n\n${answer.text}\n\nFold this into our conversation.`,
    });
    if (!this.graph.edges.some((e) => e.type === "rollup" && e.from === fromId && e.to === toId))
      this.graph.edges.push({ id: randomUUID(), from: fromId, to: toId, type: "rollup", createdAt: Date.now() });
    this.save();
  }

  async send(id: string, message: string) {
    const n = this.node(id);
    if (!n.threadId) throw new Error("This node hasn't started yet");
    if (!message.trim()) throw new Error("Message is empty");
    await this.t3.call("t3_thread_send", { threadId: n.threadId, message, mode: "auto" });
  }

  async messages(id: string): Promise<Message[]> {
    const n = this.node(id);
    if (!n.threadId) return n.prompt ? [{ id: "prompt", role: "user", text: n.prompt }] : [];
    const out: Message[] = [];
    let after = -1;
    for (let page = 0; page < 50; page++) {
      const r = await this.t3.call<{ items: Item[]; nextPosition: number | null; hasMore: boolean }>("t3_thread_read", {
        threadId: n.threadId,
        afterPosition: after,
        limit: 100,
        maxCharsPerItem: 20000,
      });
      for (const i of r.items ?? []) {
        if (i.type === "user_message" || i.type === "assistant_message")
          out.push({ id: i.itemId, role: i.type === "user_message" ? "user" : "assistant", text: i.text ?? "", at: i.updatedAt });
      }
      if (!r.hasMore || r.nextPosition == null) break;
      after = r.nextPosition;
    }
    // A branch's first message is the context preamble Graph T3 wrote; show what the user asked.
    if (n.parentId && out[0]?.role === "user") out[0] = { ...out[0], text: n.prompt };
    return out;
  }

  update(id: string, patch: { position?: unknown; title?: unknown }) {
    const n = this.node(id);
    const p = patch.position as GraphNode["position"];
    if (p && Number.isFinite(p.x) && Number.isFinite(p.y)) n.position = { x: p.x, y: p.y };
    if (typeof patch.title === "string" && patch.title.trim()) n.title = patch.title.trim();
    this.save();
  }

  /** Removes a node (and its edges) from the graph. The T3 thread is left alone. */
  remove(id: string) {
    this.graph.nodes = this.graph.nodes.filter((n) => n.id !== id);
    this.graph.edges = this.graph.edges.filter((e) => e.from !== id && e.to !== id);
    for (const n of this.graph.nodes) if (n.parentId === id) n.parentId = null;
    this.save();
  }

  retry(id: string) {
    const n = this.node(id);
    if (n.threadId || this.launching.has(n.id)) throw new Error("This node has already started");
    delete n.launchError;
    this.save();
    return n.kind === "discuss" ? this.launch(n) : this.advanceQueue();
  }
}

/** T3 tool errors arrive as "tool: {json}"; keep the human message. */
function readableError(err: unknown) {
  const raw = String((err as Error)?.message ?? err);
  const msg = raw.match(/"message":"((?:[^"\\]|\\.)*)"/)?.[1];
  return msg ? JSON.parse(`"${msg}"`) : raw;
}

function titleFrom(prompt: string) {
  const line = prompt.split("\n")[0].trim();
  return line.length > 60 ? line.slice(0, 57) + "…" : line;
}

/** T3 returns links as markdown: [title](t3-thread://v2/env/thread). */
function deepLink(link: string) {
  return link.match(/\((t3-thread:\/\/[^)]+)\)/)?.[1] ?? (/^(t3-thread|https?):\/\//.test(link) ? link : undefined);
}

function findThreadId(v: unknown): string | null {
  if (!v || typeof v !== "object") return null;
  const o = v as Record<string, unknown>;
  if (typeof o.threadId === "string") return o.threadId;
  for (const k of ["thread", "result", "data"]) {
    const found = findThreadId(o[k]);
    if (found) return found;
  }
  return null;
}
