import { serve } from "@hono/node-server";
import { serveStatic } from "@hono/node-server/serve-static";
import { Hono } from "hono";
import { streamSSE } from "hono/streaming";
import { randomUUID } from "node:crypto";
import { readFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import type { Board, Member, ThreadCard } from "../shared/board.js";
import type { AppState } from "../shared/types.js";
import { Bridge, environmentOf, runOf } from "./bridge.js";
import { readJson, writeJson } from "./files.js";
import { RoomLink } from "./room.js";
import { T3 } from "./t3.js";

const PORT = Number(process.env.PORT ?? 4317);
const SELF = `http://127.0.0.1:${PORT}`;
const UI = process.env.NODE_ENV === "production" ? SELF : "http://127.0.0.1:5317";
const SERVICE = (process.env.COLLABCORE_SERVICE ?? "http://127.0.0.1:8787").replace(/\/$/, "");
const COLORS = ["#d6336c", "#0b7285", "#1864ab", "#2b8a3e", "#d9480f", "#6741d9"];

/** The running T3 Code server writes its origin here. */
function t3Origin() {
  if (process.env.T3_ORIGIN) return process.env.T3_ORIGIN;
  try {
    const rt = JSON.parse(readFileSync(join(homedir(), ".t3/userdata/server-runtime.json"), "utf8"));
    if (rt.origin) return String(rt.origin);
  } catch {}
  return "http://127.0.0.1:3773";
}

const t3 = new T3(t3Origin, `${SELF}/oauth/callback`);
const bridge = new Bridge(t3);

// ---- identity and rooms (data dir) ----
type Identity = { id?: string; name?: string; color?: string };
type SavedRoom = { id: string; secret: string; name: string; service: string };
type Rooms = { current: string | null; rooms: SavedRoom[] };

let identity = readJson<Identity>("identity.json", {});
let rooms = readJson<Rooms>("rooms.json", { current: null, rooms: [] });

function me(): Member | null {
  return identity.id && identity.name && identity.color ? { id: identity.id, name: identity.name, color: identity.color } : null;
}
const currentRoom = () => rooms.rooms.find((r) => r.id === rooms.current) ?? null;
const wsUrl = (r: SavedRoom) => `${r.service.replace(/^http/, "ws")}/rooms/${r.id}/ws?secret=${encodeURIComponent(r.secret)}`;

let link: RoomLink | null = null;
function openRoom() {
  link?.close();
  const r = currentRoom();
  link = r && me() ? new RoomLink(wsUrl(r), () => me()!) : null;
}

/** Resolves once the room accepts the secret, or throws a plain reason. */
function tryRoom(url: string): Promise<void> {
  return new Promise((resolve, reject) => {
    const ws = new WebSocket(url);
    const timer = setTimeout(() => (ws.close(), reject(new Error("The board didn't answer. Check the link and try again."))), 8000);
    ws.addEventListener("open", () => (clearTimeout(timer), ws.close(), resolve()));
    ws.addEventListener("error", () => (clearTimeout(timer), reject(new Error("That link didn't open a board. Check it and try again."))));
  });
}

function joinRoom(r: SavedRoom) {
  rooms = { current: r.id, rooms: [...rooms.rooms.filter((x) => x.id !== r.id), r] };
  writeJson("rooms.json", rooms);
  openRoom();
}

// ---- T3 Code ----
let projects: AppState["projects"] = [];
let models: AppState["models"] = [];

async function loadProjects() {
  const r = await t3.call<{ projects: { id: string; title: string; archivedAt: string | null }[] }>("t3_project_list", { limit: 100 });
  const caps = await t3.call<{
    providers: { providerInstanceId: string; displayName: string; constraints: string[]; models: { id: string; label?: string }[] }[];
  }>("orchestrator_capabilities", {});
  projects = r.projects.filter((p) => !p.archivedAt).map((p) => ({ id: p.id, name: p.title }));
  models = caps.providers
    .filter((p) => !p.constraints.length)
    .flatMap((p) => p.models.map((m) => ({ instanceId: p.providerInstanceId, model: m.id, label: `${m.label ?? m.id} · ${p.displayName}` })));
}

async function connect() {
  await t3.connect();
  if (t3.status.state === "connected") await loadProjects().catch(() => {});
}

// Every 3 s: reconnect to T3 Code if needed, read my threads, and push changed facts for the cards I own.
let busy = false;
setInterval(async () => {
  if (busy) return;
  busy = true;
  try {
    if (t3.status.state === "offline") await connect();
    if (t3.status.state !== "connected") return;
    if (!projects.length) await loadProjects().catch(() => {});
    await bridge.list();
    const board = link?.connected ? link.board : null;
    const id = me()?.id;
    if (!board || !id) return;
    for (const p of await bridge.patches(board, id)) link!.send({ op: "card.patch", id: p.id, patch: { facts: p.facts } });
  } catch (err) {
    console.error("update:", (err as Error).message);
  } finally {
    busy = false;
  }
}, 3000);

function state(): AppState {
  const r = currentRoom();
  const attached = new Set(
    Object.values(link?.board?.cards ?? {}).flatMap((c) => (c.kind === "thread" && c.t3 ? [c.t3.threadId] : [])),
  );
  return {
    t3: t3.status,
    me: me(),
    room: r ? { id: r.id, name: link?.board?.name ?? r.name, wsUrl: wsUrl(r), shareLink: `${r.service}/rooms/${r.id}#${r.secret}` } : null,
    threads: bridge.threads.filter((t) => !attached.has(t.threadId)),
    projects,
    models,
  };
}

/** A thread card on the current board that this member owns. */
function myCard(id: string): { board: Board; card: ThreadCard } {
  const board = link?.board;
  const card = board?.cards[id];
  if (!board || !card || card.kind !== "thread") throw new Error("That card isn't on the board");
  if (card.ownerId !== me()?.id) throw new Error("Only the card's owner can do that");
  return { board, card };
}

/** The first message: the goal, plus what it is part of, so the agent knows the bigger picture. */
function launchMessage(board: Board, card: ThreadCard) {
  const lines = [`Goal: ${card.goal.trim() || card.title}`];
  const seen = new Set([card.id]);
  for (let p = board.cards[card.parentId ?? ""]; p?.kind === "thread" && !seen.has(p.id); p = board.cards[p.parentId ?? ""]) {
    seen.add(p.id);
    lines.push(`This is part of: ${p.title}${p.goal.trim() ? `: ${p.goal.trim()}` : ""}`);
  }
  return lines.join("\n");
}

// ---- HTTP ----
const app = new Hono();

app.onError((err, c) => c.json({ error: err.message }, 400));

// Only this machine's CollabCore UI may drive the API: blocks DNS rebinding (Host) and
// cross-site form/fetch posts (Origin), since every route can start coding agents.
const ALLOWED = new Set([`127.0.0.1:${PORT}`, `localhost:${PORT}`, ...(process.env.NODE_ENV === "production" ? [] : ["127.0.0.1:5317", "localhost:5317"])]);
app.use("*", async (c, next) => {
  const host = c.req.header("host") ?? "";
  const origin = c.req.header("origin");
  if (!ALLOWED.has(host)) return c.text("Forbidden host", 403);
  if (origin && !ALLOWED.has(new URL(origin).host)) return c.text("Forbidden origin", 403);
  if (c.req.header("sec-fetch-site") === "cross-site") return c.text("Forbidden", 403);
  await next();
});

app.get("/api/state", (c) => c.json(state()));

app.get("/api/events", (c) =>
  streamSSE(c, async (stream) => {
    let last = "";
    let lastWrite = 0;
    while (!stream.aborted) {
      const next = JSON.stringify(state());
      if (next !== last) {
        last = next;
        lastWrite = Date.now();
        await stream.writeSSE({ data: next });
      } else if (Date.now() - lastWrite > 10_000) {
        // Heartbeat: lets the client notice a dead connection and reconnect.
        lastWrite = Date.now();
        await stream.writeSSE({ event: "ping", data: "" });
      }
      await stream.sleep(250);
    }
  }),
);

app.post("/api/connect", async (c) => {
  await connect();
  return c.json(t3.status);
});

app.get("/oauth/callback", async (c) => {
  const code = c.req.query("code");
  const error = c.req.query("error");
  if (error || !code) return c.html(page(`T3 Code didn't approve the connection (${error ?? "no code"}).`));
  try {
    await t3.finishAuth(code, c.req.query("state"));
  } catch (err) {
    return c.html(page((err as Error).message));
  }
  if (t3.status.state === "connected") await loadProjects().catch(() => {});
  return c.redirect(UI);
});

app.post("/api/me", async (c) => {
  const name = String((await c.req.json()).name ?? "").trim().slice(0, 60);
  if (!name) throw new Error("Pick a name");
  identity = { id: identity.id ?? randomUUID(), name, color: identity.color ?? COLORS[Math.floor(Math.random() * COLORS.length)] };
  writeJson("identity.json", identity);
  if (link) link.hello();
  else openRoom();
  return c.json(state());
});

app.post("/api/rooms", async (c) => {
  const name = String((await c.req.json()).name ?? "").trim();
  if (!name) throw new Error("Give the board a name");
  const res = await fetch(`${SERVICE}/rooms`, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ name }) });
  if (!res.ok) throw new Error(`Couldn't create the board (${res.status})`);
  const r = (await res.json()) as { id: string; secret: string; name: string };
  joinRoom({ ...r, service: SERVICE });
  return c.json(state());
});

app.post("/api/rooms/join", async (c) => {
  let r: SavedRoom;
  try {
    const u = new URL(String((await c.req.json()).link ?? "").trim());
    const id = /^\/rooms\/([A-Za-z0-9_-]{1,64})$/.exec(u.pathname)?.[1];
    const secret = decodeURIComponent(u.hash.slice(1));
    if (!id || !secret) throw new Error();
    r = { id, secret, name: "Board", service: u.origin };
  } catch {
    throw new Error("That doesn't look like a board link");
  }
  await tryRoom(wsUrl(r));
  joinRoom(r);
  return c.json(state());
});

app.post("/api/cards/:id/launch", async (c) => {
  const { board, card } = myCard(c.req.param("id"));
  if (card.t3) throw new Error("This card already has a thread");
  const { projectId, instanceId, model } = await c.req.json();
  const r = await t3.call<{ threadId: string; link?: string; status: string | null }>("t3_thread_launch", {
    projectId,
    title: card.title,
    message: launchMessage(board, card),
    modelSelection: { instanceId, model },
    clientRequestId: `collabcore:${card.id}`,
  });
  let environmentId = environmentOf(r.link);
  if (!environmentId) {
    await bridge.list();
    environmentId = bridge.threads.find((t) => t.threadId === r.threadId)?.environmentId ?? null;
  }
  if (!environmentId) throw new Error("T3 Code started the thread but didn't say where it lives");
  // T3 Code reports the new run's status right away; the 3 s loop takes over from here.
  const facts = { run: runOf(r.status ?? "idle"), pendingRequests: 0, pullRequests: [], latest: null, seenAt: new Date().toISOString() };
  link!.send({ op: "card.patch", id: card.id, patch: { t3: { environmentId, threadId: r.threadId }, facts, updatedAt: facts.seenAt } });
  return c.json({ ok: true });
});

app.post("/api/cards/:id/attach", async (c) => {
  const { card } = myCard(c.req.param("id"));
  if (card.t3) throw new Error("This card already has a thread");
  const { threadId } = await c.req.json();
  const thread = bridge.threads.find((t) => t.threadId === threadId);
  if (!thread) throw new Error("That thread isn't in your T3 Code");
  link!.send({
    op: "card.patch",
    id: card.id,
    patch: { t3: { environmentId: thread.environmentId, threadId }, updatedAt: new Date().toISOString() },
  });
  return c.json({ ok: true });
});

if (process.env.NODE_ENV === "production") {
  app.use("/*", serveStatic({ root: "./dist" }));
  app.get("*", serveStatic({ path: "./dist/index.html" }));
}

function page(msg: string) {
  const esc = msg.replace(/[&<>"']/g, (ch) => `&#${ch.charCodeAt(0)};`);
  return `<!doctype html><meta charset="utf-8"><title>CollabCore</title><body style="font:15px system-ui;background:#ecebe6;color:#1b1c20;display:grid;place-items:center;height:100vh;margin:0"><p>${esc} <a style="color:#3730a3" href="${UI}">Back to CollabCore</a></p>`;
}

serve({ fetch: app.fetch, port: PORT, hostname: "127.0.0.1" }, () => console.log(`CollabCore server on ${SELF}`));
openRoom();
connect();
