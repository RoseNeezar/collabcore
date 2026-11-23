import type { Message, ModelSelection, NodeKind } from "../shared/types";

async function req<T>(method: string, path: string, body?: unknown): Promise<T> {
  const res = await fetch(path, {
    method,
    headers: body ? { "Content-Type": "application/json" } : undefined,
    body: body ? JSON.stringify(body) : undefined,
  });
  const data = await res.json().catch(() => ({}));
  if (!res.ok) throw new Error(data.error ?? `${res.status} ${res.statusText}`);
  return data as T;
}

export type ThreadSummary = { threadId: string; projectId: string; title: string; status: string; updatedAt: string };

export const api = {
  connect: () => req("POST", "/api/connect"),
  addRoot: (b: { projectId: string; prompt: string; kind: NodeKind; title?: string; position?: { x: number; y: number }; modelSelection?: ModelSelection }) =>
    req("POST", "/api/nodes", b),
  branch: (id: string, b: { prompt: string; kind: NodeKind; title?: string; modelSelection?: ModelSelection }) => req("POST", `/api/nodes/${id}/branch`, b),
  rollUp: (id: string, targetId: string) => req("POST", `/api/nodes/${id}/rollup`, { targetId }),
  send: (id: string, message: string) => req("POST", `/api/nodes/${id}/send`, { message }),
  retry: (id: string) => req("POST", `/api/nodes/${id}/retry`),
  messages: (id: string) => req<Message[]>("GET", `/api/nodes/${id}/messages`),
  move: (id: string, position: { x: number; y: number }) => req("PATCH", `/api/nodes/${id}`, { position }),
  remove: (id: string) => req("DELETE", `/api/nodes/${id}`),
  threads: () => req<ThreadSummary[]>("GET", "/api/threads"),
  importThread: (t: ThreadSummary) => req("POST", "/api/nodes/import", t),
};
