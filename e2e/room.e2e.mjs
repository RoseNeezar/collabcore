// End-to-end check of the room service: starts a real `wrangler dev`, drives it over HTTP and WebSocket.
// Run with: npm run test:room
import { spawn } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { applyOp } from "../src/shared/board.ts";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const PORT = Number(process.env.ROOM_PORT ?? 8787);
const BASE = `http://127.0.0.1:${PORT}`;
const persistDir = mkdtempSync(path.join(tmpdir(), "collabcore-room-"));

let failures = 0;
function check(name, ok, detail = "") {
  if (!ok) failures++;
  console.log(`${ok ? "PASS" : "FAIL"} ${name}${!ok && detail ? ` -- ${detail}` : ""}`);
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// ---- wrangler process -------------------------------------------------------------------------
let wrangler = null;
const logs = [];

function startWrangler() {
  const child = spawn(
    path.join(root, "node_modules/.bin/wrangler"),
    ["dev", "--config", "service/wrangler.jsonc", "--ip", "127.0.0.1", "--port", String(PORT), "--persist-to", persistDir, "--show-interactive-dev-session=false"],
    { cwd: root, detached: true, stdio: ["ignore", "pipe", "pipe"], env: { ...process.env, WRANGLER_SEND_METRICS: "false", CI: "1" } },
  );
  child.stdout.on("data", (d) => logs.push(String(d)));
  child.stderr.on("data", (d) => logs.push(String(d)));
  child.exited = new Promise((r) => child.once("exit", r));
  wrangler = child;
}

async function stopWrangler(signal = "SIGTERM") {
  const child = wrangler;
  if (!child || child.exitCode !== null || child.signalCode !== null) return;
  const killGroup = (sig) => {
    try {
      process.kill(-child.pid, sig);
    } catch {}
  };
  killGroup(signal);
  const timedOut = await Promise.race([child.exited.then(() => false), sleep(8000).then(() => true)]);
  if (timedOut) {
    killGroup("SIGKILL");
    await child.exited;
  }
  // wrangler exits before workerd always releases the port; wait until it does.
  for (let i = 0; i < 50 && (await isUp()); i++) await sleep(100);
}

async function isUp() {
  try {
    return (await fetch(`${BASE}/health`)).ok;
  } catch {
    return false;
  }
}

async function waitForHealth() {
  for (let i = 0; i < 240; i++) {
    if (wrangler.exitCode !== null) throw new Error(`wrangler exited early (${wrangler.exitCode})\n${logs.join("")}`);
    if (await isUp()) return;
    await sleep(250);
  }
  throw new Error(`wrangler did not become healthy\n${logs.join("")}`);
}

// ---- websocket client -------------------------------------------------------------------------
function connect(id, secret) {
  const ws = new WebSocket(`ws://127.0.0.1:${PORT}/rooms/${id}/ws?secret=${encodeURIComponent(secret)}`);
  const client = { ws, messages: [], waiters: [], closed: null };
  client.opened = new Promise((resolve) => {
    ws.addEventListener("open", () => resolve(true));
    ws.addEventListener("error", () => resolve(false));
    ws.addEventListener("close", () => resolve(false));
  });
  client.closedPromise = new Promise((resolve) =>
    ws.addEventListener("close", (e) => {
      client.closed = { code: e.code, reason: e.reason };
      resolve(client.closed);
      client.waiters.forEach((w) => w());
    }),
  );
  ws.addEventListener("message", (e) => {
    client.messages.push(JSON.parse(e.data));
    client.waiters.forEach((w) => w());
  });
  client.send = (m) => ws.send(typeof m === "string" ? m : JSON.stringify(m));
  client.waitFor = async (pred, what, timeout = 10000) => {
    const deadline = Date.now() + timeout;
    for (;;) {
      const hit = client.messages.find(pred);
      if (hit) return hit;
      if (Date.now() > deadline) throw new Error(`timed out waiting for ${what}`);
      await new Promise((resolve) => {
        client.waiters.push(resolve);
        setTimeout(resolve, 100);
      });
    }
  };
  client.waitClosed = (timeout = 5000) => Promise.race([client.closedPromise, sleep(timeout).then(() => null)]);
  return client;
}

async function join(id, secret, member) {
  const c = connect(id, secret);
  if (!(await c.opened)) throw new Error("socket did not open");
  c.send({ t: "hello", member });
  c.snapshot = await c.waitFor((m) => m.t === "snapshot", "snapshot");
  return c;
}

/** Rebuild the board a client sees: its snapshot plus every op it received, through the shared applyOp. */
const boardOf = (c) => c.messages.reduce((b, m) => (m.t === "snapshot" ? m.board : m.t === "op" ? applyOp(b, m.op) : b), null);

const alice = { id: "m-alice", name: "Alice", color: "#e11d48" };
const bob = { id: "m-bob", name: "Bob", color: "#2563eb" };
const card = { id: "c1", kind: "thread", x: 10, y: 20, updatedAt: "2026-01-01T00:00:00Z", ownerId: alice.id, parentId: null, title: "Auth", goal: "Ship login", t3: null, facts: null, closed: null };
const facts = { run: "running", pendingRequests: 0, pullRequests: [], latest: null, seenAt: "2026-01-01T00:00:01Z" };

for (const sig of ["SIGINT", "SIGTERM"]) process.on(sig, () => stopWrangler("SIGKILL").finally(() => process.exit(1)));

const openSockets = [];
async function main() {
  if (await isUp()) throw new Error(`port ${PORT} is already serving /health; set ROOM_PORT to a free port`);
  startWrangler();
  await waitForHealth();

  // 1. create room, auth
  const created = await (await fetch(`${BASE}/rooms`, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ name: "Test board" }) })).json();
  check("1a POST /rooms returns id, secret, name", typeof created.id === "string" && typeof created.secret === "string" && created.name === "Test board", JSON.stringify(created));
  check("1b secret is 32 random bytes, url-safe", /^[A-Za-z0-9_-]{43}$/.test(created.secret), created.secret);
  const { id, secret } = created;

  const wrong = connect(id, "wrong-secret");
  check("1c wrong secret is refused", (await wrong.opened) === false);
  const forbidden = await fetch(`${BASE}/rooms/${id}/ws?secret=nope`);
  check("1d wrong secret answers 403", forbidden.status === 403, `status ${forbidden.status}`);
  const unknown = await fetch(`${BASE}/rooms/doesnotexist/ws?secret=${secret}`);
  check("1e unknown room answers 404", unknown.status === 404, `status ${unknown.status}`);
  const pre = await fetch(`${BASE}/rooms`, { method: "OPTIONS", headers: { Origin: "http://localhost:5173", "Access-Control-Request-Method": "POST" } });
  const evil = await fetch(`${BASE}/rooms`, { method: "OPTIONS", headers: { Origin: "http://evil.example", "Access-Control-Request-Method": "POST" } });
  check("1f CORS preflight allows localhost, refuses other origins", pre.status === 204 && pre.headers.get("access-control-allow-origin") === "http://localhost:5173" && evil.status === 403, `${pre.status} ${evil.status}`);

  // 2. hello, snapshot, presence
  const A = await join(id, secret, alice);
  openSockets.push(A);
  const B = await join(id, secret, bob);
  openSockets.push(B);
  check("2a both clients get a snapshot", A.snapshot.t === "snapshot" && B.snapshot.t === "snapshot");
  check("2b snapshot contains the joining member", B.snapshot.board.members[bob.id]?.name === "Bob" && B.snapshot.board.id === id && B.snapshot.board.name === "Test board");
  const both = (m) => m.t === "presence" && m.online.length === 2 && m.online.includes(alice.id) && m.online.includes(bob.id);
  await A.waitFor(both, "presence with two members");
  await B.waitFor(both, "presence with two members");
  check("2c presence shows two members to both", true);

  // 3. ops, echo, concurrent patches
  A.send({ t: "op", op: { op: "card.add", card } });
  const bAdd = await B.waitFor((m) => m.t === "op" && m.op.op === "card.add", "card.add on B");
  const aEcho = await A.waitFor((m) => m.t === "op" && m.op.op === "card.add", "card.add echo on A");
  check("3a B receives A's card.add, by A", bAdd.by === alice.id && bAdd.op.card.id === "c1");
  check("3b A receives its own echo", aEcho.by === alice.id);
  B.send({ t: "op", op: { op: "card.patch", id: "c1", patch: { x: 300, y: 400 } } });
  A.send({ t: "op", op: { op: "card.patch", id: "c1", patch: { facts } } });
  const patches = (c) => c.messages.filter((m) => m.t === "op" && m.op.op === "card.patch").length;
  for (const c of [A, B]) await c.waitFor(() => patches(c) >= 2, "both patches");
  for (const [who, c] of [["A", A], ["B", B]]) {
    const got = boardOf(c).cards.c1;
    check(`3c ${who} ends with both x/y and facts`, got.x === 300 && got.y === 400 && got.facts?.run === "running", JSON.stringify(got));
  }
  const cardsAndWires = (c) => JSON.stringify([boardOf(c).cards, boardOf(c).wires]);
  check("3d A and B hold identical cards and wires", cardsAndWires(A) === cardsAndWires(B));
  check("3e A learned the later joiner's name", boardOf(A).members[bob.id]?.name === "Bob");

  // 4. bad input closes only that socket
  const beforeA = A.messages.length;
  B.send("{this is not json");
  const bClosed = await B.waitClosed();
  check("4a malformed JSON closes that socket with a 4xxx code and reason", bClosed && bClosed.code >= 4000 && bClosed.code < 5000 && bClosed.reason.length > 0, JSON.stringify(bClosed));
  check("4b the other client was not disconnected", A.closed === null);
  await A.waitFor((m) => m.t === "presence" && m.online.length === 1 && m.online[0] === alice.id, "presence after B left");
  A.send({ t: "op", op: { op: "board.rename", name: "Renamed" } });
  await A.waitFor((m) => m.t === "op" && m.op.op === "board.rename", "echo after bad client");
  check("4c the other client still works, saw presence drop, and got no op from the bad message", A.messages.slice(beforeA).every((m) => m.t !== "op" || m.op.op === "board.rename"));

  const early = connect(id, secret);
  await early.opened;
  early.send({ t: "op", op: { op: "card.del", id: "c1" } });
  const earlyClosed = await early.waitClosed();
  check("4d op before hello is rejected with 4xxx", earlyClosed?.code >= 4000 && earlyClosed.code < 5000, JSON.stringify(earlyClosed));
  const unknownOp = await join(id, secret, { id: "m-eve", name: "Eve", color: "#000000" });
  unknownOp.send({ t: "op", op: { op: "board.explode" } });
  const unknownClosed = await unknownOp.waitClosed();
  check("4e unknown op name is rejected with 4xxx", unknownClosed?.code >= 4000 && unknownClosed.code < 5000, JSON.stringify(unknownClosed));
  const big = await join(id, secret, { id: "m-big", name: "Big", color: "#000000" });
  big.send({ t: "op", op: { op: "board.rename", name: "x".repeat(300 * 1024) } });
  const bigClosed = await big.waitClosed();
  check("4f message over 256 KB is rejected with 4xxx", bigClosed?.code >= 4000 && bigClosed.code < 5000, JSON.stringify(bigClosed));
  check("4g none of the rejected messages reached A", !A.messages.some((m) => m.t === "op" && (m.op.op === "card.del" || m.op.op === "board.explode" || (m.op.op === "board.rename" && m.op.name.length > 200))));
  A.send({ t: "op", op: { op: "card.patch", id: "c1", patch: { title: "Auth v2" } } });
  await A.waitFor((m) => m.t === "op" && m.op.op === "card.patch" && m.op.patch.title === "Auth v2", "final echo");
  check("4h room still serves A after all the abuse", true);
  A.ws.close();
  await A.waitClosed();

  // 5. restart wrangler on the same persist dir
  await stopWrangler();
  check("5a wrangler stopped", !(await isUp()));
  startWrangler();
  await waitForHealth();
  const C = await join(id, secret, { id: "m-carol", name: "Carol", color: "#16a34a" });
  openSockets.push(C);
  const got = C.snapshot.board.cards.c1;
  check("5b after restart the snapshot still has the card", !!got && got.title === "Auth v2");
  check("5c ...with its position", got?.x === 300 && got?.y === 400, JSON.stringify(got));
  check("5d ...and its facts", got?.facts?.run === "running" && got.facts.seenAt === facts.seenAt, JSON.stringify(got?.facts));
  check("5e ...and the board name and earlier members", C.snapshot.board.name === "Renamed" && !!C.snapshot.board.members[alice.id] && !!C.snapshot.board.members[bob.id]);
  C.ws.close();
}

try {
  await main();
} catch (err) {
  failures++;
  console.log(`FAIL unexpected error -- ${err?.stack ?? err}`);
  if (process.env.ROOM_LOGS) console.log(logs.join(""));
} finally {
  for (const c of openSockets) try { c.ws.close(); } catch {}
  await stopWrangler();
  rmSync(persistDir, { recursive: true, force: true });
}
console.log(failures === 0 ? "\nALL PASS" : `\n${failures} FAILED`);
process.exit(failures === 0 ? 0 : 1);
