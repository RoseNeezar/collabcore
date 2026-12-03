import type { AppState } from "../shared/types";

async function post<T>(path: string, body: unknown = {}): Promise<T> {
  const res = await fetch(path, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) });
  const data = await res.json().catch(() => ({}));
  if (!res.ok) throw new Error(data.error ?? `${res.status} ${res.statusText}`);
  return data as T;
}

export const api = {
  connect: () => post("/api/connect"),
  setName: (name: string) => post<AppState>("/api/me", { name }),
  createRoom: (name: string) => post<AppState>("/api/rooms", { name }),
  joinRoom: (link: string) => post<AppState>("/api/rooms/join", { link }),
  launch: (cardId: string, b: { projectId: string; instanceId: string; model: string }) => post(`/api/cards/${cardId}/launch`, b),
  attach: (cardId: string, threadId: string) => post(`/api/cards/${cardId}/attach`, { threadId }),
};

/** "just now", "4 min ago", "2 h ago", "3 d ago". */
export function ago(iso: string, now = Date.now()) {
  const s = Math.max(0, (now - Date.parse(iso)) / 1000);
  if (s < 45) return "just now";
  if (s < 3600) return `${Math.round(s / 60)} min ago`;
  if (s < 86400) return `${Math.round(s / 3600)} h ago`;
  return `${Math.round(s / 86400)} d ago`;
}
