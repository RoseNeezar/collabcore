import { serve } from "@hono/node-server";
import { serveStatic } from "@hono/node-server/serve-static";
import { Hono } from "hono";
import { streamSSE } from "hono/streaming";
import { readFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import type { Snapshot } from "../shared/types.js";
import { GraphStore } from "./graph.js";
import { T3 } from "./t3.js";

const PORT = Number(process.env.PORT ?? 4317);
const SELF = `http://127.0.0.1:${PORT}`;
const UI = process.env.NODE_ENV === "production" ? SELF : "http://127.0.0.1:5317";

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
const store = new GraphStore(t3);
let projects: Snapshot["projects"] = [];

async function loadProjects() {
  const r = await t3.call<{ projects: { id: string; title: string; archivedAt: string | null }[] }>("t3_project_list", {
    limit: 200,
  });
  projects = r.projects.filter((p) => !p.archivedAt).map((p) => ({ id: p.id, name: p.title }));
  const caps = await t3.call<{
    providers: { providerInstanceId: string; displayName: string; constraints: string[]; models: { id: string; label?: string }[] }[];
  }>("orchestrator_capabilities", {});
  models = caps.providers
    .filter((p) => !p.constraints.length)
    .flatMap((p) =>
      p.models.map((m) => ({ instanceId: p.providerInstanceId, model: m.id, label: `${m.label ?? m.id} · ${p.displayName}` })),
    );
}
let models: Snapshot["models"] = [];

function snapshot(): Snapshot {
  return { connection: t3.status, nodes: store.liveNodes(), edges: store.graph.edges, projects, models };
}

// ---- live updates to the UI ----
const listeners = new Set<() => void>();
store.onChange = () => listeners.forEach((fn) => fn());

async function connect() {
  const before = t3.status.state;
  await t3.connect();
  if (t3.status.state === "connected") await loadProjects().catch(() => {});
  if (before !== t3.status.state) store.onChange();
}

let polling = false;
setInterval(async () => {
  if (polling) return;
  polling = true;
  try {
    if (t3.status.state !== "connected") {
      if (t3.status.state === "offline") await connect();
    } else {
      if (!projects.length) await loadProjects().catch(() => {});
      await store.poll();
    }
  } catch (err) {
    console.error("poll:", (err as Error).message);
  } finally {
    polling = false;
  }
}, 2000);

// ---- HTTP ----
const app = new Hono();

app.onError((err, c) => c.json({ error: err.message }, 400));

// Only this machine's Graph T3 UI may drive the API: blocks DNS rebinding (Host) and
// cross-site form/fetch posts (Origin), since every route can start coding agents.
const ALLOWED = new Set(["127.0.0.1:4317", "localhost:4317", "127.0.0.1:5317", "localhost:5317", new URL(SELF).host]);
app.use("*", async (c, next) => {
  const host = c.req.header("host") ?? "";
  const origin = c.req.header("origin");
  if (!ALLOWED.has(host)) return c.text("Forbidden host", 403);
  if (origin && !ALLOWED.has(new URL(origin).host)) return c.text("Forbidden origin", 403);
  if (c.req.header("sec-fetch-site") === "cross-site") return c.text("Forbidden", 403);
  await next();
});

app.get("/api/state", (c) => c.json(snapshot()));

app.get("/api/events", (c) =>
  streamSSE(c, async (stream) => {
    let dirty = true;
    const mark = () => (dirty = true);
    listeners.add(mark);
    stream.onAbort(() => {
      listeners.delete(mark);
    });
    let lastWrite = 0;
    while (!stream.aborted) {
      if (dirty) {
        dirty = false;
        lastWrite = Date.now();
        await stream.writeSSE({ data: JSON.stringify(snapshot()) });
      } else if (Date.now() - lastWrite > 10_000) {
        // Heartbeat: lets the client notice a dead connection (e.g. behind a proxy) and reconnect.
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
  store.onChange();
  return c.redirect(UI);
});

app.get("/api/threads", async (c) => {
  const r = await t3.call<{ threads: { threadId: string; projectId: string; title: string; status: string; updatedAt: string }[] }>(
    "t3_thread_list",
    { allProjects: true, limit: 40, includeSubagents: false },
  );
  const known = new Set(store.graph.nodes.map((n) => n.threadId));
  return c.json(r.threads.filter((t) => !known.has(t.threadId)));
});

app.post("/api/nodes", async (c) => c.json(await store.addRoot(await c.req.json())));
app.post("/api/nodes/import", async (c) => c.json(store.importThread(await c.req.json())));
app.post("/api/nodes/:id/branch", async (c) => c.json(await store.branch(c.req.param("id"), await c.req.json())));
app.post("/api/nodes/:id/rollup", async (c) => {
  const { targetId } = await c.req.json();
  await store.rollUp(c.req.param("id"), targetId);
  return c.json({ ok: true });
});
app.post("/api/nodes/:id/send", async (c) => {
  await store.send(c.req.param("id"), (await c.req.json()).message ?? "");
  return c.json({ ok: true });
});
app.post("/api/nodes/:id/retry", async (c) => {
  await store.retry(c.req.param("id"));
  return c.json({ ok: true });
});
app.get("/api/nodes/:id/messages", async (c) => c.json(await store.messages(c.req.param("id"))));
app.patch("/api/nodes/:id", async (c) => {
  store.update(c.req.param("id"), await c.req.json());
  return c.json({ ok: true });
});
app.delete("/api/nodes/:id", (c) => {
  store.remove(c.req.param("id"));
  return c.json({ ok: true });
});

if (process.env.NODE_ENV === "production") {
  app.use("/*", serveStatic({ root: "./dist" }));
  app.get("*", serveStatic({ path: "./dist/index.html" }));
}

function page(msg: string) {
  const esc = msg.replace(/[&<>"']/g, (ch) => `&#${ch.charCodeAt(0)};`);
  return `<!doctype html><meta charset="utf-8"><title>Graph T3</title><body style="font:15px system-ui;background:#0d0e10;color:#e8e6e3;display:grid;place-items:center;height:100vh;margin:0"><p>${esc} <a style="color:#ff8a3d" href="${UI}">Back to Graph T3</a></p>`;
}

serve({ fetch: app.fetch, port: PORT, hostname: "127.0.0.1" }, () => console.log(`Graph T3 server on ${SELF}`));
connect();
