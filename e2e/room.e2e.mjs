// End-to-end check of the room service: starts a real `wrangler dev`, drives it over HTTP and WebSocket.
// Run with: npm run test:room
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, readdirSync, rmSync } from "node:fs";
import http from "node:http";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { PROTOCOL_VERSION, applyOp, collisionsOf, openItemsFor, rollupOf } from "../src/shared/board.ts";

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

function startWrangler(opts = {}) {
  const config = opts.config ?? "service/wrangler.selfhost.jsonc";
  const dir = opts.persistDir ?? persistDir;
  const varArgs = [];
  // Stored sharing is off by default in the deployed config; most checks here use it, so the harness turns it on.
  for (const [k, v] of Object.entries({ STORED_MODE_ENABLED: "true", ...(opts.vars ?? {}) })) {
    if (v !== undefined) varArgs.push("--var", `${k}:${v}`);
  }
  const child = spawn(
    path.join(root, "node_modules/.bin/wrangler"),
    ["dev", "--config", config, "--ip", "127.0.0.1", "--port", String(PORT), "--persist-to", dir, ...varArgs, "--show-interactive-dev-session=false"],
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
function connect(id, secret, opts = {}) {
  const url = opts.querySecret
    ? `ws://127.0.0.1:${PORT}/rooms/${id}/ws?secret=${encodeURIComponent(secret)}`
    : `ws://127.0.0.1:${PORT}/rooms/${id}/ws`;
  const headers = opts.querySecret ? {} : { Authorization: `Bearer ${secret}` };
  if (opts.accountToken) headers["X-Account-Token"] = opts.accountToken;
  const ws = new WebSocket(url, { headers });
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

/** Each test member is one install: its member secret is fixed per member id (43 base64url chars). */
const memberSecret = (id) => createHash("sha256").update(`room-e2e:${id}`).digest("base64url");

async function join(id, secret, member, protocolVersion = PROTOCOL_VERSION) {
  const c = connect(id, secret);
  if (!(await c.opened)) throw new Error("socket did not open");
  const hello = { t: "hello", member, secret: memberSecret(member.id) };
  c.send(protocolVersion === undefined ? hello : { ...hello, protocolVersion });
  c.snapshot = await c.waitFor((m) => m.t === "snapshot", "snapshot");
  return c;
}

function countR2Blobs(dir) {
  let count = 0;
  function walk(p) {
    try {
      for (const e of readdirSync(p, { withFileTypes: true })) {
        const full = path.join(p, e.name);
        if (e.isDirectory()) walk(full);
        else if (full.includes("/r2/") && full.includes("/blobs/")) count++;
      }
    } catch {}
  }
  walk(dir);
  return count;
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
  const queryRefused = connect(id, secret, { querySecret: true });
  check("1c2 ?secret= query param on WS is refused", (await queryRefused.opened) === false);
  const forbidden = await fetch(`${BASE}/rooms/${id}/ws`, { headers: { Authorization: "Bearer nope" } });
  check("1d wrong secret answers 403", forbidden.status === 403 && forbidden.headers.get("x-collabcore-service") === "2", `status ${forbidden.status}`);
  const unknown = await fetch(`${BASE}/rooms/doesnotexist/ws`, { headers: { Authorization: `Bearer ${secret}` } });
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

  // 6. invariants: ownership, validation, limits, proto-keys, topology, history cap, restart delete
  const A2 = await join(id, secret, alice);
  const B2 = await join(id, secret, bob);
  openSockets.push(A2, B2);

  // 6a. ownership, profile protection, empty board rename
  B2.send({ t: "op", op: { op: "card.patch", id: "c1", patch: { title: "HIJACKED", ownerId: bob.id } } });
  B2.send({ t: "op", op: { op: "card.del", id: "c1" } });
  B2.send({ t: "op", op: { op: "member.put", member: { id: alice.id, name: "HACKED", color: "#000" } } });
  B2.send({ t: "op", op: { op: "board.rename", name: "   " } });
  const M = await join(id, secret, { id: alice.id, name: "Mallory", color: "#000" });
  openSockets.push(M);

  // 6b. bad values, duplicate id, size caps, bad PRs, non-https URL, deep nesting
  B2.send({ t: "op", op: { op: "card.add", card: { ...card, id: "c1", ownerId: bob.id } } });
  A2.send({ t: "op", op: { op: "card.add", card: { id: "bad-type", kind: "thread", x: 0, y: 0 } } });
  A2.send({ t: "op", op: { op: "card.patch", id: "c1", patch: { x: "oops" } } });
  A2.send({ t: "op", op: { op: "card.add", card: { ...card, id: "big-title", title: "T".repeat(201) } } });
  A2.send({ t: "op", op: { op: "card.patch", id: "c1", patch: { facts: { ...facts, pullRequests: [{ number: -1, url: "https://example.com/1", title: null, state: "open", review: null }] } } } });
  A2.send({ t: "op", op: { op: "card.patch", id: "c1", patch: { facts: { ...facts, pullRequests: [{ number: 1.5, url: "https://example.com/1", title: null, state: "open", review: null }] } } } });
  A2.send({ t: "op", op: { op: "card.patch", id: "c1", patch: { facts: { ...facts, pullRequests: [{ number: 7, url: "javascript:alert(1)", title: null, state: "open", review: null }] } } } });
  const deep = await join(id, secret, { id: "m-deep", name: "Deep", color: "#000" });
  deep.ws.send(`{"t":"op","op":{"op":"card.patch","id":"c1","patch":{"deep":${"[".repeat(130)}${"]".repeat(130)}}}}`);
  const deepClosed = await deep.waitClosed();
  check("6a deeply nested JSON closes socket with 4xxx", deepClosed?.code >= 4000 && deepClosed.code < 5000, JSON.stringify(deepClosed));

  // 6c. emoji note length parity (300 emoji = 300 chars, 600 UTF-16 units) & proto keys
  B2.send({ t: "op", op: { op: "ask.add", ask: { id: "ask-emoji", cardId: "c1", from: bob.id, to: alice.id, note: "😀".repeat(300), at: "2026-01-01T00:00:02Z" } } });
  await A2.waitFor((m) => m.t === "op" && m.op.op === "ask.add" && m.op.ask.id === "ask-emoji", "emoji ask");
  B2.send({ t: "op", op: { op: "ask.add", ask: { id: "ask-proto", cardId: "c1", from: bob.id, to: "constructor", note: "x", at: "2026-01-01T00:00:02Z" } } });
  A2.send({ t: "op", op: { op: "card.patch", id: "toString", patch: { title: "phantom" } } });
  A2.send({ t: "op", op: { op: "wire.add", wire: { id: "w-proto", from: "toString", to: "c1" } } });

  // 6d. parent cycles/missing and wire self-loop/duplicates
  A2.send({ t: "op", op: { op: "card.add", card: { ...card, id: "c2", parentId: "c1" } } });
  await A2.waitFor((m) => m.t === "op" && m.op.op === "card.add" && m.op.card.id === "c2", "c2 added");
  A2.send({ t: "op", op: { op: "card.patch", id: "c1", patch: { parentId: "c2" } } }); // cycle
  A2.send({ t: "op", op: { op: "card.patch", id: "c1", patch: { parentId: "c1" } } }); // self
  A2.send({ t: "op", op: { op: "card.patch", id: "c1", patch: { parentId: "missing" } } }); // missing
  A2.send({ t: "op", op: { op: "wire.add", wire: { id: "w-self", from: "c1", to: "c1" } } });
  A2.send({ t: "op", op: { op: "wire.add", wire: { id: "w-ok", from: "c1", to: "c2" } } });
  A2.send({ t: "op", op: { op: "wire.add", wire: { id: "w-dup", from: "c1", to: "c2" } } });
  await A2.waitFor((m) => m.t === "op" && m.op.op === "wire.add" && m.op.wire.id === "w-ok", "w-ok added");

  // 6e. bounded PR history entries per op
  const manyPrs = Array.from({ length: 30 }, (_, i) => ({ number: i + 1, url: `https://github.com/a/b/pull/${i + 1}`, title: `PR ${i + 1}`, state: "merged", review: null }));
  A2.send({ t: "op", op: { op: "card.patch", id: "c1", patch: { facts: { ...facts, pullRequests: manyPrs } } } });
  await A2.waitFor((m) => m.t === "op" && m.op.op === "card.patch" && m.op.patch.facts?.pullRequests?.length === 30, "30 PRs patch");

  // 6f. prototype-named card delete persists across restart
  A2.send({ t: "op", op: { op: "card.add", card: { ...card, id: "hasOwnProperty" } } });
  await A2.waitFor((m) => m.t === "op" && m.op.op === "card.add" && m.op.card.id === "hasOwnProperty", "proto card added");
  A2.send({ t: "op", op: { op: "card.del", id: "hasOwnProperty" } });
  await A2.waitFor((m) => m.t === "op" && m.op.op === "card.del" && m.op.id === "hasOwnProperty", "proto card deleted");

  const checkSock = await join(id, secret, { id: "m-check", name: "Check", color: "#000" });
  openSockets.push(checkSock);
  const snap = checkSock.snapshot.board;
  check("6b ownership, profile, and board name protected", snap.cards.c1?.title === "Auth v2" && snap.cards.c1?.ownerId === alice.id && snap.members[alice.id]?.name === "Alice" && snap.name === "Renamed");
  check("6c bad cards, patches, proto keys, cycles, bad wires refused", !snap.cards["bad-type"] && !snap.cards["big-title"] && !Object.prototype.hasOwnProperty.call(snap.cards, "toString") && snap.cards.c1.x === 300 && snap.cards.c1.parentId === null && Object.keys(snap.wires).join(",") === "w-ok" && Object.keys(snap.asks).join(",") === "ask-emoji");
  const prHist = snap.history.filter((h) => h.event.type === "pr");
  check("6d PR history entries capped per op (<= 10)", prHist.length === 10, `got ${prHist.length}`);

  A2.ws.close();
  B2.ws.close();
  M.ws.close();
  checkSock.ws.close();
  await stopWrangler();
  startWrangler();
  await waitForHealth();
  const afterRestart = await join(id, secret, { id: "m-check2", name: "Check2", color: "#000" });
  openSockets.push(afterRestart);
  check("6e deleted 'hasOwnProperty' card stays deleted across restart", !Object.prototype.hasOwnProperty.call(afterRestart.snapshot.board.cards, "hasOwnProperty"));
  afterRestart.ws.close();

  // 7. Context rules: ownership, validation, dedupe, limits, history, cascade delete, persistence
  const CA = await join(id, secret, alice);
  const CB = await join(id, secret, bob);
  openSockets.push(CA, CB);
  const ctxAt = "2026-01-01T00:01:00Z";

  // 7a. valid board link, thread link, and thread file by owner Alice; board link by Bob
  CA.send({ t: "op", op: { op: "context.add", item: { id: "ctx-board-1", kind: "link", url: "https://www.notion.so/Checkout-spec-123", title: "Checkout spec", source: "notion", addedBy: alice.id, at: ctxAt, scope: { kind: "board" } } } });
  await CA.waitFor((m) => m.t === "op" && m.op.op === "context.add" && m.op.item.id === "ctx-board-1", "ctx-board-1");
  const hBoardAdd = await CA.waitFor((m) => m.t === "history" && m.entry.event.type === "context-added" && m.entry.event.label === "Checkout spec", "history board context added");

  CA.send({ t: "op", op: { op: "context.add", item: { id: "ctx-t1-1", kind: "link", url: "https://www.figma.com/file/abc/Mobile-flow", title: "Figma mobile flow", source: "figma", addedBy: alice.id, at: ctxAt, scope: { kind: "thread", cardId: "c1" } } } });
  await CA.waitFor((m) => m.t === "op" && m.op.op === "context.add" && m.op.item.id === "ctx-t1-1", "ctx-t1-1");
  const hThreadAdd = await CA.waitFor((m) => m.t === "history" && m.entry.event.type === "context-added" && m.entry.cardId === "c1" && m.entry.event.label === "Figma mobile flow", "history thread context added");

  CA.send({ t: "op", op: { op: "context.add", item: { id: "ctx-t1-file", kind: "file", name: "payments-api.pdf", size: 12345, addedBy: alice.id, at: ctxAt, scope: { kind: "thread", cardId: "c1" } } } });
  await CA.waitFor((m) => m.t === "op" && m.op.op === "context.add" && m.op.item.id === "ctx-t1-file", "ctx-t1-file");

  CB.send({ t: "op", op: { op: "context.add", item: { id: "ctx-board-bob", kind: "link", url: "https://github.com/acme/repo", title: "Repo", source: "github", addedBy: bob.id, at: ctxAt, scope: { kind: "board" } } } });
  await CB.waitFor((m) => m.t === "op" && m.op.op === "context.add" && m.op.item.id === "ctx-board-bob", "ctx-board-bob");

  check("7a history written by room for board and thread context", hBoardAdd.entry.cardId === "" && hThreadAdd.entry.cardId === "c1");

  // 7b. refused ops (dropped silently without closing WS):
  // - non-owner adding to Alice's thread
  CB.send({ t: "op", op: { op: "context.add", item: { id: "ctx-bad-nonowner", kind: "link", url: "https://example.com/nope", title: "Sneak", source: "link", addedBy: bob.id, at: ctxAt, scope: { kind: "thread", cardId: "c1" } } } });
  // - forged addedBy
  CB.send({ t: "op", op: { op: "context.add", item: { id: "ctx-bad-forged", kind: "link", url: "https://example.com/forged", title: "Forged", source: "link", addedBy: alice.id, at: ctxAt, scope: { kind: "board" } } } });
  // - non-adder removing Alice's item
  CB.send({ t: "op", op: { op: "context.del", id: "ctx-board-1" } });
  // - non-https url, too-long url, too-long title, spoofed source, extra private field
  CA.send({ t: "op", op: { op: "context.add", item: { id: "ctx-bad-http", kind: "link", url: "http://example.com/insecure", title: "HTTP", source: "link", addedBy: alice.id, at: ctxAt, scope: { kind: "board" } } } });
  CA.send({ t: "op", op: { op: "context.add", item: { id: "ctx-bad-js", kind: "link", url: "javascript:alert(1)", title: "JS", source: "link", addedBy: alice.id, at: ctxAt, scope: { kind: "board" } } } });
  CA.send({ t: "op", op: { op: "context.add", item: { id: "ctx-bad-url-len", kind: "link", url: "https://example.com/" + "a".repeat(2050), title: "Long URL", source: "link", addedBy: alice.id, at: ctxAt, scope: { kind: "board" } } } });
  CA.send({ t: "op", op: { op: "context.add", item: { id: "ctx-bad-title", kind: "link", url: "https://example.com/t", title: "x".repeat(201), source: "link", addedBy: alice.id, at: ctxAt, scope: { kind: "board" } } } });
  CA.send({ t: "op", op: { op: "context.add", item: { id: "ctx-bad-source", kind: "link", url: "https://example.com/spoof", title: "Spoof", source: "notion", addedBy: alice.id, at: ctxAt, scope: { kind: "board" } } } });
  CA.send({ t: "op", op: { op: "context.add", item: { id: "ctx-bad-extra", kind: "file", name: "a.txt", size: 10, localPath: "/etc/passwd", addedBy: alice.id, at: ctxAt, scope: { kind: "thread", cardId: "c1" } } } });
  // - board-scoped file, negative size, float size, >25MB size, too-long file name
  CA.send({ t: "op", op: { op: "context.add", item: { id: "ctx-bad-board-file", kind: "file", name: "secret.pdf", size: 100, addedBy: alice.id, at: ctxAt, scope: { kind: "board" } } } });
  CA.send({ t: "op", op: { op: "context.add", item: { id: "ctx-bad-neg-size", kind: "file", name: "a.txt", size: -1, addedBy: alice.id, at: ctxAt, scope: { kind: "thread", cardId: "c1" } } } });
  CA.send({ t: "op", op: { op: "context.add", item: { id: "ctx-bad-float-size", kind: "file", name: "a.txt", size: 1.5, addedBy: alice.id, at: ctxAt, scope: { kind: "thread", cardId: "c1" } } } });
  CA.send({ t: "op", op: { op: "context.add", item: { id: "ctx-bad-big-file", kind: "file", name: "huge.bin", size: 25 * 1024 * 1024 + 1, addedBy: alice.id, at: ctxAt, scope: { kind: "thread", cardId: "c1" } } } });
  CA.send({ t: "op", op: { op: "context.add", item: { id: "ctx-bad-fname", kind: "file", name: "f".repeat(201), size: 10, addedBy: alice.id, at: ctxAt, scope: { kind: "thread", cardId: "c1" } } } });
  // - duplicate url in same scope (both board and thread)
  CA.send({ t: "op", op: { op: "context.add", item: { id: "ctx-dup-board", kind: "link", url: "https://www.notion.so/Checkout-spec-123", title: "Dup board", source: "notion", addedBy: alice.id, at: ctxAt, scope: { kind: "board" } } } });
  CA.send({ t: "op", op: { op: "context.add", item: { id: "ctx-dup-thread", kind: "link", url: "https://www.figma.com/file/abc/Mobile-flow", title: "Dup thread", source: "figma", addedBy: alice.id, at: ctxAt, scope: { kind: "thread", cardId: "c1" } } } });
  // - MCP metadata validation: private text forbidden, bad via/docKind/fetchedAt refused
  CA.send({ t: "op", op: { op: "context.add", item: { id: "ctx-bad-text", kind: "link", url: "https://www.notion.so/Private-1", title: "Has text", source: "notion", via: "mcp", text: "secret body", addedBy: alice.id, at: ctxAt, scope: { kind: "thread", cardId: "c1" } } } });
  CA.send({ t: "op", op: { op: "context.add", item: { id: "ctx-bad-via", kind: "link", url: "https://www.notion.so/BadVia-1", title: "Bad via", source: "notion", via: "scrape", addedBy: alice.id, at: ctxAt, scope: { kind: "thread", cardId: "c1" } } } });
  CA.send({ t: "op", op: { op: "context.add", item: { id: "ctx-bad-dockind", kind: "link", url: "https://www.notion.so/BadKind-1", title: "Bad kind", source: "notion", docKind: "Page With Spaces!", addedBy: alice.id, at: ctxAt, scope: { kind: "thread", cardId: "c1" } } } });
  CA.send({ t: "op", op: { op: "context.add", item: { id: "ctx-bad-fetched", kind: "link", url: "https://www.notion.so/BadFetch-1", title: "Bad fetch", source: "notion", via: "mcp", fetchedAt: "x".repeat(41), addedBy: alice.id, at: ctxAt, scope: { kind: "thread", cardId: "c1" } } } });

  // 7b2. valid MCP metadata item + owner context.patch + refused patches
  CA.send({ t: "op", op: { op: "context.add", item: { id: "ctx-t1-mcp", kind: "link", url: "https://www.notion.so/Roadmap-0123456789abcdef0123456789abcdef", title: "Q4 Roadmap", source: "notion", docKind: "page", via: "mcp", fetchedAt: ctxAt, addedBy: alice.id, at: ctxAt, scope: { kind: "thread", cardId: "c1" } } } });
  await CA.waitFor((m) => m.t === "op" && m.op.op === "context.add" && m.op.item.id === "ctx-t1-mcp", "ctx-t1-mcp accepted");
  const refreshedAt = "2026-04-12T10:05:00Z";
  // refused patches: non-owner, file target, empty patch, private text field
  CB.send({ t: "op", op: { op: "context.patch", id: "ctx-t1-mcp", patch: { title: "Hijacked" } } });
  CA.send({ t: "op", op: { op: "context.patch", id: "ctx-t1-file", patch: { title: "Nope" } } });
  CA.send({ t: "op", op: { op: "context.patch", id: "ctx-t1-mcp", patch: {} } });
  CA.send({ t: "op", op: { op: "context.patch", id: "ctx-t1-mcp", patch: { text: "private" } } });
  // valid owner patch (refresh)
  CA.send({ t: "op", op: { op: "context.patch", id: "ctx-t1-mcp", patch: { title: "Q4 Roadmap (v2)", docKind: "page", via: "mcp", fetchedAt: refreshedAt } } });
  await CB.waitFor((m) => m.t === "op" && m.op.op === "context.patch" && m.op.id === "ctx-t1-mcp", "ctx-t1-mcp patch broadcast");

  // 7c. limits: fill thread c2 to 20 items, 21st refused; fill board to 50 items, 51st refused
  for (let i = 0; i < 20; i++) {
    CA.send({ t: "op", op: { op: "context.add", item: { id: `ctx-c2-${i}`, kind: "link", url: `https://example.com/c2/${i}`, title: `T${i}`, source: "link", addedBy: alice.id, at: ctxAt, scope: { kind: "thread", cardId: "c2" } } } });
  }
  await CA.waitFor((m) => m.t === "op" && m.op.op === "context.add" && m.op.item.id === "ctx-c2-19", "20th thread item accepted");
  CA.send({ t: "op", op: { op: "context.add", item: { id: "ctx-c2-20", kind: "link", url: "https://example.com/c2/20", title: "T20", source: "link", addedBy: alice.id, at: ctxAt, scope: { kind: "thread", cardId: "c2" } } } });

  // board already has 2 items (ctx-board-1, ctx-board-bob); add 48 more to hit 50, then try 51st
  for (let i = 0; i < 48; i++) {
    CA.send({ t: "op", op: { op: "context.add", item: { id: `ctx-b-${i}`, kind: "link", url: `https://example.com/b/${i}`, title: `B${i}`, source: "link", addedBy: alice.id, at: ctxAt, scope: { kind: "board" } } } });
  }
  await CA.waitFor((m) => m.t === "op" && m.op.op === "context.add" && m.op.item.id === "ctx-b-47", "50th board item accepted");
  CA.send({ t: "op", op: { op: "context.add", item: { id: "ctx-b-48", kind: "link", url: "https://example.com/b/48", title: "B48", source: "link", addedBy: alice.id, at: ctxAt, scope: { kind: "board" } } } });

  // 7d. adder can delete own item -> history entry written
  CB.send({ t: "op", op: { op: "context.del", id: "ctx-board-bob" } });
  await CA.waitFor((m) => m.t === "op" && m.op.op === "context.del" && m.op.id === "ctx-board-bob", "bob deleted own item");
  const hBoardDel = await CA.waitFor((m) => m.t === "history" && m.entry.event.type === "context-removed" && m.entry.event.label === "Repo", "history board context removed");

  // 7e. deleting card c2 cascades to its 20 thread-scoped context items
  CA.send({ t: "op", op: { op: "card.del", id: "c2" } });
  await CA.waitFor((m) => m.t === "op" && m.op.op === "card.del" && m.op.id === "c2", "c2 deleted for cascade");

  const ctxCheck = await join(id, secret, { id: "m-ctx-check", name: "CtxCheck", color: "#111" });
  openSockets.push(ctxCheck);
  const cSnap = ctxCheck.snapshot.board.contexts;
  const c2Remaining = Object.values(cSnap).filter((c) => c.scope.kind === "thread" && c.scope.cardId === "c2");
  const boardItems = Object.values(cSnap).filter((c) => c.scope.kind === "board");
  check("7b invalid, non-owner, non-https, spoofed, dup, and bad file ops refused silently",
    !cSnap["ctx-bad-nonowner"] && !cSnap["ctx-bad-forged"] && !!cSnap["ctx-board-1"] &&
    !cSnap["ctx-bad-http"] && !cSnap["ctx-bad-js"] && !cSnap["ctx-bad-url-len"] &&
    !cSnap["ctx-bad-title"] && !cSnap["ctx-bad-source"] && !cSnap["ctx-bad-extra"] &&
    !cSnap["ctx-bad-board-file"] && !cSnap["ctx-bad-neg-size"] && !cSnap["ctx-bad-float-size"] &&
    !cSnap["ctx-bad-big-file"] && !cSnap["ctx-bad-fname"] && !cSnap["ctx-dup-board"] && !cSnap["ctx-dup-thread"] &&
    !cSnap["ctx-bad-text"] && !cSnap["ctx-bad-via"] && !cSnap["ctx-bad-dockind"] && !cSnap["ctx-bad-fetched"] &&
    CA.ws.readyState === WebSocket.OPEN && CB.ws.readyState === WebSocket.OPEN);
  check("7b2 MCP metadata item and owner refresh patch accepted without text",
    cSnap["ctx-t1-mcp"]?.title === "Q4 Roadmap (v2)" &&
    cSnap["ctx-t1-mcp"]?.docKind === "page" &&
    cSnap["ctx-t1-mcp"]?.via === "mcp" &&
    cSnap["ctx-t1-mcp"]?.fetchedAt === refreshedAt &&
    cSnap["ctx-t1-mcp"]?.text === undefined);
  check("7c over-limit thread (21st) and board (51st) adds refused", !cSnap["ctx-c2-20"] && !cSnap["ctx-b-48"] && boardItems.length === 49);
  check("7d adder delete worked and wrote history", !cSnap["ctx-board-bob"] && hBoardDel.entry.by === bob.id);
  check("7e deleted card's context items removed with it", c2Remaining.length === 0 && !!cSnap["ctx-t1-1"] && !!cSnap["ctx-t1-file"]);

  CA.ws.close();
  CB.ws.close();
  ctxCheck.ws.close();
  await stopWrangler();
  startWrangler();
  await waitForHealth();
  const ctxAfterRestart = await join(id, secret, { id: "m-ctx-restart", name: "CtxRestart", color: "#222" });
  openSockets.push(ctxAfterRestart);
  const cAfter = ctxAfterRestart.snapshot.board.contexts;
  check("7f context state and cascade delete survive restart",
    !!cAfter["ctx-board-1"] && !!cAfter["ctx-t1-1"] && !!cAfter["ctx-t1-file"] &&
    cAfter["ctx-t1-mcp"]?.title === "Q4 Roadmap (v2)" && cAfter["ctx-t1-mcp"]?.fetchedAt === refreshedAt &&
    !cAfter["ctx-board-bob"] && !cAfter["ctx-c2-0"]);
  ctxAfterRestart.ws.close();

  // ---- 8. Sharing mode (none / direct / stored), per-item share, R2 auth, ephemeral signalling ----
  // 8a. invalid sharingMode on POST /rooms rejected; default is "none"; one-time board.sharing transition
  const badModeRes = await fetch(`${BASE}/rooms`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ name: "Bad mode", sharingMode: "relay" }),
  });
  check("8a1 invalid sharingMode rejected (400)", badModeRes.status === 400);

  const upRes = await fetch(`${BASE}/rooms`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ name: "Upgrade board" }),
  });
  const upRoom = await upRes.json();
  const UA = await join(upRoom.id, upRoom.secret, alice);
  const UB = await join(upRoom.id, upRoom.secret, bob);
  openSockets.push(UA, UB);
  check("8a2 new board defaults to sharingMode=none", UA.snapshot.board.sharingMode === "none");

  const validHash = "a".repeat(64);
  const shareAt = "2026-12-06T00:00:00.000Z";
  UA.send({ t: "op", op: { op: "card.add", card: { id: "sc1", kind: "thread", x: 0, y: 0, updatedAt: shareAt, ownerId: alice.id, parentId: null, title: "Share thread", goal: "", t3: null, facts: null, closed: null } } });
  await UA.waitFor((m) => m.t === "op" && m.op.op === "card.add" && m.op.card.id === "sc1", "sc1 added");
  UA.send({ t: "op", op: { op: "context.add", item: { id: "s-mcp", kind: "link", url: "https://www.notion.so/spec-1", title: "Spec", source: "notion", docKind: "page", via: "mcp", fetchedAt: shareAt, addedBy: alice.id, at: shareAt, scope: { kind: "board" } } } });
  UA.send({ t: "op", op: { op: "context.add", item: { id: "s-link", kind: "link", url: "https://example.com/plain", title: "Plain", source: "link", via: "link", addedBy: alice.id, at: shareAt, scope: { kind: "board" } } } });
  UA.send({ t: "op", op: { op: "context.add", item: { id: "s-file", kind: "file", name: "deck.pdf", size: 1024, addedBy: alice.id, at: shareAt, scope: { kind: "thread", cardId: "sc1" } } } });
  await UA.waitFor((m) => m.t === "op" && m.op.op === "context.add" && m.op.item.id === "s-file", "s-file added");

  // Sharing on a "none" board must be refused
  UA.send({ t: "op", op: { op: "context.share", id: "s-mcp", shared: true, sharedSize: 42, sharedHash: validHash } });
  // Upgrade none -> stored once
  UA.send({ t: "op", op: { op: "board.sharing", mode: "stored" } });
  await UB.waitFor((m) => m.t === "op" && m.op.op === "board.sharing" && m.op.mode === "stored", "board upgraded to stored");
  // Attempt to change stored -> direct must be rejected!
  UA.send({ t: "op", op: { op: "board.sharing", mode: "direct" } });
  // Non-owner Bob cannot share Alice's item!
  UB.send({ t: "op", op: { op: "context.share", id: "s-mcp", shared: true, sharedSize: 42, sharedHash: validHash } });
  // Plain URL-only link (via: "link") cannot be shared!
  UA.send({ t: "op", op: { op: "context.share", id: "s-link", shared: true, sharedSize: 42, sharedHash: validHash } });
  // Owner Alice CAN share MCP item and file
  UA.send({ t: "op", op: { op: "context.share", id: "s-mcp", shared: true, sharedSize: 42, sharedHash: validHash } });
  await UB.waitFor((m) => m.t === "op" && m.op.op === "context.share" && m.op.id === "s-mcp" && m.op.shared === true, "s-mcp shared");

  const upCheck = await join(upRoom.id, upRoom.secret, { id: "m-up-check", name: "Check", color: "#333" });
  openSockets.push(upCheck);
  check("8b mode immutable once set, non-owner & plain-link share refused, owner share accepted",
    upCheck.snapshot.board.sharingMode === "stored" &&
    upCheck.snapshot.board.contexts["s-mcp"]?.shared === true &&
    upCheck.snapshot.board.contexts["s-mcp"]?.sharedSize === 42 &&
    upCheck.snapshot.board.contexts["s-mcp"]?.sharedHash === validHash &&
    !upCheck.snapshot.board.contexts["s-link"]?.shared);
  upCheck.ws.close();

  // 8c. Stored mode R2 auth: secret check, non-member refused, non-owner PUT refused, member GET works, unshare deletes R2 object
  const fakeCiphertext = new Uint8Array([1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
  const badSecretPut = await fetch(`${BASE}/rooms/${upRoom.id}/content/s-mcp`, {
    method: "PUT",
    headers: { Authorization: "Bearer bad", "X-Member-Id": alice.id },
    body: fakeCiphertext,
  });
  const wrongSecretPut = await fetch(`${BASE}/rooms/${upRoom.id}/content/s-mcp`, {
    method: "PUT",
    headers: { Authorization: `Bearer ${"A".repeat(43)}`, "X-Member-Id": alice.id },
    body: fakeCiphertext,
  });
  const nonOwnerPut = await fetch(`${BASE}/rooms/${upRoom.id}/content/s-mcp`, {
    method: "PUT",
    headers: { Authorization: `Bearer ${upRoom.secret}`, "X-Member-Id": bob.id },
    body: fakeCiphertext,
  });
  const nonMemberGet = await fetch(`${BASE}/rooms/${upRoom.id}/content/s-mcp`, {
    method: "GET",
    headers: { Authorization: `Bearer ${upRoom.secret}`, "X-Member-Id": "outsider-id" },
  });
  const ownerPut = await fetch(`${BASE}/rooms/${upRoom.id}/content/s-mcp`, {
    method: "PUT",
    headers: { Authorization: `Bearer ${upRoom.secret}`, "X-Member-Id": alice.id },
    body: fakeCiphertext,
  });
  const memberGet = await fetch(`${BASE}/rooms/${upRoom.id}/content/s-mcp`, {
    method: "GET",
    headers: { Authorization: `Bearer ${upRoom.secret}`, "X-Member-Id": bob.id },
  });
  const gotBytes = new Uint8Array(await memberGet.arrayBuffer());
  check("8c1 R2 auth enforces secret, membership, and owner-only write; member can GET",
    badSecretPut.status === 403 &&
    wrongSecretPut.status === 403 &&
    nonOwnerPut.status === 403 &&
    nonMemberGet.status === 403 &&
    ownerPut.status === 204 &&
    memberGet.status === 200 &&
    gotBytes.length === fakeCiphertext.length &&
    gotBytes[0] === 1 && gotBytes[9] === 10);

  // Unsharing via WS op deletes the stored R2 object
  UA.send({ t: "op", op: { op: "context.share", id: "s-mcp", shared: false } });
  await UB.waitFor((m) => m.t === "op" && m.op.op === "context.share" && m.op.id === "s-mcp" && m.op.shared === false, "s-mcp unshared");
  const getAfterUnshare = await fetch(`${BASE}/rooms/${upRoom.id}/content/s-mcp`, {
    method: "GET",
    headers: { Authorization: `Bearer ${upRoom.secret}`, "X-Member-Id": bob.id },
  });
  // Re-share without re-uploading: GET must still be 404 because unshare deleted the R2 object!
  UA.send({ t: "op", op: { op: "context.share", id: "s-mcp", shared: true, sharedSize: 42, sharedHash: validHash } });
  await UB.waitFor((m) => m.t === "op" && m.op.op === "context.share" && m.op.id === "s-mcp" && m.op.shared === true, "s-mcp reshared");
  const getAfterReshare = await fetch(`${BASE}/rooms/${upRoom.id}/content/s-mcp`, {
    method: "GET",
    headers: { Authorization: `Bearer ${upRoom.secret}`, "X-Member-Id": bob.id },
  });
  check("8c2 unshare deletes stored R2 object", getAfterUnshare.status === 404 && getAfterReshare.status === 404);
  UA.ws.close();
  UB.ws.close();

  // 8d. Direct board: R2 refused; ephemeral signalling routed only to target, never to third member, never stored
  const dirRes = await fetch(`${BASE}/rooms`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ name: "Direct board", sharingMode: "direct" }),
  });
  const dirRoom = await dirRes.json();
  const DA = await join(dirRoom.id, dirRoom.secret, alice);
  const DB = await join(dirRoom.id, dirRoom.secret, bob);
  const DC = await join(dirRoom.id, dirRoom.secret, { id: "m-carol", name: "Carol", color: "#0f0" });
  openSockets.push(DA, DB, DC);
  DA.send({ t: "op", op: { op: "context.add", item: { id: "d-mcp", kind: "link", url: "https://www.notion.so/direct-1", title: "Direct Spec", source: "notion", docKind: "page", via: "mcp", fetchedAt: shareAt, addedBy: alice.id, at: shareAt, scope: { kind: "board" } } } });
  await DB.waitFor((m) => m.t === "op" && m.op.op === "context.add" && m.op.item.id === "d-mcp", "d-mcp added");
  DA.send({ t: "op", op: { op: "context.share", id: "d-mcp", shared: true, sharedSize: 100, sharedHash: validHash } });
  await DB.waitFor((m) => m.t === "op" && m.op.op === "context.share" && m.op.id === "d-mcp", "d-mcp shared");

  const directR2Put = await fetch(`${BASE}/rooms/${dirRoom.id}/content/d-mcp`, {
    method: "PUT",
    headers: { Authorization: `Bearer ${dirRoom.secret}`, "X-Member-Id": alice.id },
    body: fakeCiphertext,
  });
  DB.send({
    t: "signal",
    to: alice.id,
    transferId: "tx-1",
    itemId: "d-mcp",
    signal: { kind: "offer", sdp: "v=0\r\no=- 1 1 IN IP4 127.0.0.1\r\n" },
  });
  const sigAtAlice = await DA.waitFor((m) => m.t === "signal" && m.transferId === "tx-1", "alice received offer signal");
  // Flush Carol with a ping-style rename op so we can assert Carol never got the signal
  DA.send({ t: "op", op: { op: "board.rename", name: "Direct board 2" } });
  await DC.waitFor((m) => m.t === "op" && m.op.op === "board.rename", "carol synced rename");
  const carolGotSignal = DC.messages.some((m) => m.t === "signal");
  check("8d Direct board refuses R2 and routes ephemeral signal point-to-point only",
    dirRoom.sharingMode === "direct" &&
    directR2Put.status === 403 &&
    sigAtAlice.from === bob.id &&
    sigAtAlice.signal.kind === "offer" &&
    !carolGotSignal);

  // 8e. Relay: the two sockets of one transfer get each other's packets, and nobody else does.
  const relaySocket = (roomId, roomSecret, transfer) => {
    const ws = new WebSocket(`ws://127.0.0.1:${PORT}/rooms/${roomId}/relay/${transfer}`, { headers: { Authorization: `Bearer ${roomSecret}` } });
    ws.binaryType = "arraybuffer";
    const r = { ws, got: [], code: null };
    r.opened = new Promise((resolve) => {
      ws.addEventListener("open", () => resolve(true));
      for (const e of ["error", "close"]) ws.addEventListener(e, () => resolve(false));
    });
    r.closed = new Promise((resolve) => ws.addEventListener("close", (e) => resolve(e.code)));
    ws.addEventListener("message", (e) => r.got.push(Buffer.from(e.data).toString()));
    return r;
  };
  const relayed = async (r, n) => {
    for (let i = 0; i < 50 && r.got.length < n; i++) await sleep(50);
    return r.got;
  };
  const [tx1, tx2] = ["transfer-one-0123456789", "transfer-two-0123456789"];
  const [R1, R2, other] = [relaySocket(dirRoom.id, dirRoom.secret, tx1), relaySocket(dirRoom.id, dirRoom.secret, tx1), relaySocket(dirRoom.id, dirRoom.secret, tx2)];
  const relayOpen = await Promise.all([R1.opened, R2.opened, other.opened]);
  const third = relaySocket(dirRoom.id, dirRoom.secret, tx1);
  const badSecret = relaySocket(dirRoom.id, "wrong-secret", tx2);
  const storedBoard = relaySocket(id, secret, tx2);
  const refusedRelays = await Promise.all([third.opened, badSecret.opened, storedBoard.opened]);
  const before = [DA, DB, DC].map((c) => c.messages.length);
  R1.ws.send(Buffer.from("packet from one"));
  R2.ws.send(Buffer.from("packet from two"));
  check("8e relay passes packets between the two sockets of one transfer only",
    relayOpen.every(Boolean) &&
    (await relayed(R2, 1)).join() === "packet from one" &&
    (await relayed(R1, 1)).join() === "packet from two" &&
    other.got.length === 0 &&
    [DA, DB, DC].every((c, i) => c.messages.length === before[i]),
    JSON.stringify([relayOpen, R1.got, R2.got, other.got]));
  check("8f relay refuses a third socket, a wrong secret and a board that is not Direct", refusedRelays.every((ok) => ok === false), JSON.stringify(refusedRelays));
  R1.ws.send("text");
  other.ws.send(Buffer.alloc(128 * 1024 + 1));
  const relayCodes = await Promise.all([R1.closed, other.closed].map((p) => Promise.race([p, sleep(5000)])));
  check("8g relay closes on text and on an oversized message", relayCodes.every((c) => c === 4400), JSON.stringify(relayCodes));
  R2.ws.close();
  DA.ws.close();
  DB.ws.close();
  DC.ws.close();

  // 9. Production hardening: protocol version, ping/pong hibernation auto-response, WS rate/connection limits,
  //    R2 orphan cleanup, chunked stream limit, per-room R2 storage quota, Direct lookup validation, and POST /rooms flood limit.
  const prodRes = await fetch(`${BASE}/rooms`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ name: "Prod checks", sharingMode: "stored" }),
  });
  const prodRoom = await prodRes.json();

  // 9a. Protocol version refusal (old/missing version gets close code 4426 "update required")
  const oldClient = connect(prodRoom.id, prodRoom.secret);
  await oldClient.opened;
  oldClient.send({ t: "hello", member: alice, protocolVersion: 1 });
  const oldClosed = await oldClient.waitClosed();
  const missingVer = connect(prodRoom.id, prodRoom.secret);
  await missingVer.opened;
  missingVer.send({ t: "hello", member: alice });
  const missingClosed = await missingVer.waitClosed();
  check(
    "9a old or missing protocolVersion refused with 4426 update required",
    oldClosed?.code === 4426 && oldClosed?.reason === "update required" && missingClosed?.code === 4426,
    `${JSON.stringify(oldClosed)} ${JSON.stringify(missingClosed)}`,
  );

  // 9b. Hibernation edge keepalive auto-response: {"t":"ping"} -> {"t":"pong"}
  const PA = await join(prodRoom.id, prodRoom.secret, alice);
  const PB = await join(prodRoom.id, prodRoom.secret, bob);
  openSockets.push(PA, PB);
  PA.send({ t: "ping" });
  const pong = await PA.waitFor((m) => m.t === "pong", "pong");
  check("9b WebSocket hibernation auto-response answers ping with pong", pong?.t === "pong");

  // 9c. Per-connection WS message rate limit drops flooding client (4429) without hurting other clients
  const flooder = await join(prodRoom.id, prodRoom.secret, { id: "m-flood", name: "Flooder", color: "#999" });
  for (let i = 0; i < 140; i++) {
    flooder.send({ t: "op", op: { op: "board.rename", name: `Flood ${i}` } });
  }
  const floodClosed = await flooder.waitClosed();
  PA.send({ t: "op", op: { op: "board.rename", name: "After flood" } });
  const pbRenamed = await PB.waitFor((m) => m.t === "op" && m.op.op === "board.rename" && m.op.name === "After flood", "PB still healthy");
  check(
    "9c WS message flood drops offender with 4429 while room peers stay unaffected",
    floodClosed?.code === 4429 && PA.closed === null && PB.closed === null && pbRenamed.op.name === "After flood",
    `floodClosed=${JSON.stringify(floodClosed)}`,
  );

  // 9d. Per-member connection limit (max 5) drops 6th socket for same member with 4429 without hurting existing 5
  const memberSockets = [PA];
  for (let i = 0; i < 4; i++) {
    memberSockets.push(await join(prodRoom.id, prodRoom.secret, alice));
  }
  const sixth = connect(prodRoom.id, prodRoom.secret);
  await sixth.opened;
  sixth.send({ t: "hello", member: alice, protocolVersion: PROTOCOL_VERSION, secret: memberSecret(alice.id) });
  const sixthClosed = await sixth.waitClosed();
  check(
    "9d 6th concurrent connection for same member closed with 4429 while first 5 stay open",
    sixthClosed?.code === 4429 && memberSockets.every((s) => s.closed === null),
    `sixth=${JSON.stringify(sixthClosed)}`,
  );
  for (let i = 1; i < memberSockets.length; i++) memberSockets[i].ws.close();
  await sleep(100);

  // 9e. Per-room connection limit (max 64) rejects 65th with HTTP 429
  const roomLimitRoom = await (await fetch(`${BASE}/rooms`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ name: "Conn limit room" }),
  })).json();
  const roomSockets = [];
  for (let i = 0; i < 64; i++) {
    const c = connect(roomLimitRoom.id, roomLimitRoom.secret);
    if (await c.opened) roomSockets.push(c);
  }
  const over65Status = await new Promise((resolve, reject) => {
    const req = http.request(
      {
        host: "127.0.0.1",
        port: PORT,
        path: `/rooms/${roomLimitRoom.id}/ws`,
        method: "GET",
        headers: {
          Authorization: `Bearer ${roomLimitRoom.secret}`,
          Upgrade: "websocket",
          Connection: "Upgrade",
          "Sec-WebSocket-Key": "dGhlIHNhbXBsZSBub25jZQ==",
          "Sec-WebSocket-Version": "13",
        },
      },
      (res) => {
        res.resume();
        res.on("end", () => resolve(res.statusCode));
      },
    );
    req.on("error", reject);
    req.end();
  });
  check(
    "9e per-room connection cap (64) rejects 65th connection with 429",
    roomSockets.length === 64 && over65Status === 429,
    `opened=${roomSockets.length} over65=${over65Status}`,
  );
  for (const s of roomSockets) s.ws.close();

  // 9f. R2 orphan cleanup when PUT succeeded BEFORE context.share(true), then context.del or card.del runs
  const blobsBeforeOrphan = countR2Blobs(persistDir);
  PA.send({
    t: "op",
    op: {
      op: "context.add",
      item: {
        id: "orphan-ctx",
        kind: "link",
        url: "https://www.notion.so/orphan-test",
        title: "Orphan",
        source: "notion",
        via: "mcp",
        addedBy: alice.id,
        at: shareAt,
        scope: { kind: "board" },
      },
    },
  });
  await PB.waitFor((m) => m.t === "op" && m.op.op === "context.add" && m.op.item.id === "orphan-ctx", "orphan-ctx added");
  const orphanPut = await fetch(`${BASE}/rooms/${prodRoom.id}/content/orphan-ctx`, {
    method: "PUT",
    headers: { Authorization: `Bearer ${prodRoom.secret}`, "X-Member-Id": alice.id },
    body: new Uint8Array(2048).fill(9),
  });
  const blobsAfterOrphanPut = countR2Blobs(persistDir);
  // Delete without ever calling context.share(true)
  PA.send({ t: "op", op: { op: "context.del", id: "orphan-ctx" } });
  await PB.waitFor((m) => m.t === "op" && m.op.op === "context.del" && m.op.id === "orphan-ctx", "orphan-ctx deleted");
  await sleep(150);
  const blobsAfterOrphanDel = countR2Blobs(persistDir);
  check(
    "9f unshared R2 upload is deleted on context.del (no orphan left in R2)",
    orphanPut.status === 204 && blobsAfterOrphanPut === blobsBeforeOrphan + 1 && blobsAfterOrphanDel === blobsBeforeOrphan,
    `put=${orphanPut.status} before=${blobsBeforeOrphan} afterPut=${blobsAfterOrphanPut} afterDel=${blobsAfterOrphanDel}`,
  );

  // 9g. Chunked upload size enforced from real stream without Content-Length
  PA.send({
    t: "op",
    op: {
      op: "context.add",
      item: {
        id: "chunk-ctx",
        kind: "link",
        url: "https://www.notion.so/chunk-test",
        title: "Chunk",
        source: "notion",
        via: "mcp",
        addedBy: alice.id,
        at: shareAt,
        scope: { kind: "board" },
      },
    },
  });
  await PB.waitFor((m) => m.t === "op" && m.op.op === "context.add" && m.op.item.id === "chunk-ctx", "chunk-ctx added");
  const chunkStatus = await new Promise((resolve) => {
    const req = http.request(
      {
        host: "127.0.0.1",
        port: PORT,
        path: `/rooms/${prodRoom.id}/content/chunk-ctx`,
        method: "PUT",
        headers: {
          Authorization: `Bearer ${prodRoom.secret}`,
          "X-Member-Id": alice.id,
          "Transfer-Encoding": "chunked",
        },
      },
      (res) => {
        res.resume();
        res.on("end", () => resolve(res.statusCode));
      },
    );
    req.on("error", () => resolve(413));
    const chunk = Buffer.alloc(32768, 5);
    for (let i = 0; i < 4; i++) req.write(chunk); // 128 KiB > 64 KiB + 41
    req.end();
  });
  check("9g chunked upload exceeding item limit rejected with 413 from real stream", chunkStatus === 413, `status=${chunkStatus}`);

  // 9h. Per-room R2 total byte quota (100 MiB): 5th x 21 MiB upload rejected with 413; deleting one frees quota
  PA.send({
    t: "op",
    op: {
      op: "card.add",
      card: { id: "quota-card", kind: "thread", x: 0, y: 0, updatedAt: shareAt, ownerId: alice.id, parentId: null, title: "Quota", goal: "", t3: null, facts: null, closed: null },
    },
  });
  await PB.waitFor((m) => m.t === "op" && m.op.op === "card.add" && m.op.card.id === "quota-card", "quota-card added");
  const buf21 = new Uint8Array(21 * 1024 * 1024);
  const quotaStatuses = [];
  for (let i = 0; i < 5; i++) {
    const fid = `qfile-${i}`;
    PA.send({
      t: "op",
      op: {
        op: "context.add",
        item: { id: fid, kind: "file", name: `q${i}.bin`, size: buf21.byteLength, addedBy: alice.id, at: shareAt, scope: { kind: "thread", cardId: "quota-card" } },
      },
    });
    await PB.waitFor((m) => m.t === "op" && m.op.op === "context.add" && m.op.item.id === fid, `${fid} added`);
    const r = await fetch(`${BASE}/rooms/${prodRoom.id}/content/${fid}`, {
      method: "PUT",
      headers: { Authorization: `Bearer ${prodRoom.secret}`, "X-Member-Id": alice.id },
      body: buf21,
    });
    quotaStatuses.push(r.status);
  }
  // Delete card -> cascades all 4 stored objects, freeing room quota so a new upload succeeds and zero blobs remain
  PA.send({ t: "op", op: { op: "card.del", id: "quota-card" } });
  await PB.waitFor((m) => m.t === "op" && m.op.op === "card.del" && m.op.id === "quota-card", "quota-card deleted");
  await sleep(200);
  const blobsAfterCascade = countR2Blobs(persistDir);
  check(
    "9h per-room 100 MiB R2 quota rejects 5th 21 MiB upload (413) and card.del cascades all R2 blobs",
    quotaStatuses.slice(0, 4).every((s) => s === 204) && quotaStatuses[4] === 413 && blobsAfterCascade === blobsBeforeOrphan,
    `statuses=${quotaStatuses.join(",")} blobs=${blobsAfterCascade}/${blobsBeforeOrphan}`,
  );

  // 9i. Direct mode address lookup validation and persistence across restart
  const badLookup1 = await fetch(`${BASE}/rooms`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ name: "Bad", sharingMode: "direct", directLookup: { kind: "custom", server: "stun://evil.com:3478" } }),
  });
  const badLookup2 = await fetch(`${BASE}/rooms`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ name: "Bad", sharingMode: "stored", directLookup: { kind: "none" } }),
  });
  const customLookupRoom = await (await fetch(`${BASE}/rooms`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ name: "Custom Lookup", sharingMode: "direct", directLookup: { kind: "custom", server: "lookup.team.internal:3478" } }),
  })).json();
  PA.ws.close();
  PB.ws.close();
  await stopWrangler();
  startWrangler();
  await waitForHealth();
  const LC = await join(customLookupRoom.id, customLookupRoom.secret, alice);
  openSockets.push(LC);
  check(
    "9i Direct lookup validated on POST /rooms and persisted across restart",
    badLookup1.status === 400 &&
      badLookup2.status === 400 &&
      LC.snapshot.board.directLookup?.kind === "custom" &&
      LC.snapshot.board.directLookup?.server === "lookup.team.internal:3478",
    `bad=${badLookup1.status},${badLookup2.status} persisted=${JSON.stringify(LC.snapshot.board.directLookup)}`,
  );
  LC.ws.close();

  // 9j. Logs never contain any room secret
  const allLogs = logs.join("");
  check("9j service logs never contain room secrets", !allLogs.includes(secret) && !allLogs.includes(prodRoom.secret));

  // 9v. Contract v3: roles, refused replies, gatekeeper effects, maps, ledger, history cap, derived values
  const v3 = await (
    await fetch(`${BASE}/rooms`, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ name: "V3 board", sharingMode: "stored" }) })
  ).json();
  const own = { id: "v3-own", name: "Olive", color: "#111111" };
  const cre = { id: "v3-cre", name: "Cara", color: "#222222" };
  const asg = { id: "v3-asg", name: "Asa", color: "#333333" };
  const oth = { id: "v3-oth", name: "Otto", color: "#444444" };
  const VO = await join(v3.id, v3.secret, own);
  const VC = await join(v3.id, v3.secret, cre);
  const VA = await join(v3.id, v3.secret, asg);
  const VX = await join(v3.id, v3.secret, oth);
  openSockets.push(VO, VC, VA, VX);
  check(
    "9v-a first hello becomes board owner; v3 board fields in the snapshot",
    VO.snapshot.board.ownerId === own.id && VC.snapshot.board.ownerId === own.id && VC.snapshot.board.project === null &&
      ["maps", "regions", "notices", "proposals", "decisions", "ledger"].every((k) => JSON.stringify(VC.snapshot.board[k]) === "{}"),
    JSON.stringify({ ownerId: VC.snapshot.board.ownerId, project: VC.snapshot.board.project }),
  );
  const op = (c, o) => c.send({ t: "op", op: o });
  const echo = (c, pred, what) => c.waitFor((m) => m.t === "op" && pred(m.op, m.by), what);
  const refusedOn = (c, name, id) => c.waitFor((m) => m.t === "refused" && m.op === name && m.id === id, `refused ${name} ${id}`);
  const settle = async (c, cardId) => {
    const y = Math.random();
    op(c, { op: "card.patch", id: cardId, patch: { y } });
    await echo(c, (o) => o.op === "card.patch" && o.id === cardId && o.patch.y === y, "settle echo");
  };
  const emptyScope = { regions: [], sources: [], endpoints: [] };
  const tcard = (id, ownerId, parentId, extra = {}) => ({
    id, kind: "thread", x: 0, y: 0, updatedAt: "2026-12-15T00:00:00Z", ownerId, parentId, title: id, goal: "", t3: null, facts: null, closed: null,
    assigneeId: null, spec: null, scope: emptyScope, ...extra,
  });
  op(VC, { op: "card.add", card: tcard("v3-root", cre.id, null) });
  op(VC, { op: "card.add", card: tcard("v3-fe", cre.id, "v3-root", { assigneeId: asg.id, scope: { regions: [], sources: ["m1/p1"], endpoints: ["POST /quotes"] } }) });
  op(VC, { op: "card.add", card: tcard("v3-be", cre.id, "v3-root", { scope: { regions: [], sources: [], endpoints: ["POST /quotes"] } }) });
  op(VC, { op: "card.add", card: tcard("v3-other", cre.id, "v3-root", { scope: { regions: [], sources: ["m1/p2"], endpoints: ["GET /users"] } }) });
  op(VX, { op: "card.add", card: tcard("v3-x", oth.id, null) });
  await echo(VO, (o) => o.op === "card.add" && o.card.id === "v3-other", "v3 cards");
  await echo(VO, (o) => o.op === "card.add" && o.card.id === "v3-x", "v3-x card");

  // Ownership: a member who is not creator, assignee or board owner.
  const v3facts = (prs) => ({ run: "running", pendingRequests: 0, pullRequests: prs, latest: null, seenAt: "2026-12-15T00:00:01Z" });
  op(VX, { op: "card.patch", id: "v3-fe", patch: { facts: v3facts([]) } });
  op(VX, { op: "card.del", id: "v3-fe" });
  const xPatch = await refusedOn(VX, "card.patch", "v3-fe");
  const xDel = await refusedOn(VX, "card.del", "v3-fe");
  check(
    "9v-b non-driver facts patch and delete are refused with a reason to the sender",
    typeof xPatch.reason === "string" && xPatch.reason.length > 0 && typeof xDel.reason === "string" && xDel.reason.length > 0 &&
      !VO.messages.some((m) => m.t === "refused"),
    JSON.stringify([xPatch, xDel]),
  );
  op(VA, { op: "card.patch", id: "v3-fe", patch: { facts: v3facts([]) } });
  await echo(VA, (o, by) => o.op === "card.patch" && o.id === "v3-fe" && o.patch.facts && by === asg.id, "assignee facts");
  op(VA, { op: "card.patch", id: "v3-fe", patch: { title: "renamed by assignee" } });
  const aTitle = await refusedOn(VA, "card.patch", "v3-fe");
  op(VO, { op: "card.del", id: "v3-x" });
  await echo(VO, (o, by) => o.op === "card.del" && o.id === "v3-x" && by === own.id, "owner delete");
  check(
    "9v-c assignee facts patch accepted, assignee title patch refused, board owner deletes another member's card",
    boardOf(VX).cards["v3-fe"].facts?.run === "running" && !!aTitle.reason && !boardOf(VX).cards["v3-x"] && boardOf(VX).cards["v3-fe"].title === "v3-fe",
    JSON.stringify(aTitle),
  );

  // board.project: board owner only.
  op(VX, { op: "board.project", project: { id: "proj-x", title: "Nope" } });
  const xProj = await refusedOn(VX, "board.project", null);
  op(VO, { op: "board.project", project: { id: "proj-1", title: "Quotes app" } });
  await echo(VX, (o, by) => o.op === "board.project" && by === own.id, "project set");
  check("9v-d only the board owner sets board.project", !!xProj.reason && boardOf(VX).project?.id === "proj-1", JSON.stringify(boardOf(VX).project));

  // Proposals: out of scope bounces, clean is open, duplicate bounces.
  const prop = (id, target, change) => ({ id, from: "v3-fe", to: "v3-root", by: asg.id, change, reason: "the form needs it", target, at: "2026-12-15T00:00:02Z" });
  op(VA, { op: "proposal.add", proposal: prop("pr-out", { kind: "region", id: "r-unknown" }, "Move the button") });
  op(VA, { op: "proposal.add", proposal: prop("pr-ok", { kind: "contract", id: "POST /quotes" }, "Add field  amount") });
  op(VA, { op: "proposal.add", proposal: prop("pr-dup", { kind: "contract", id: "POST /quotes" }, "add field amount") });
  await echo(VO, (o) => o.op === "proposal.add" && o.proposal.id === "pr-dup", "three proposals");
  await settle(VA, "v3-fe");
  const pb = boardOf(VO);
  const bounces = Object.values(pb.notices).filter((n) => n.kind === "bounce" && n.to === "v3-fe");
  check(
    "9v-e out-of-scope proposal is bounced with the reason, a bounce notice lands on the sender's card",
    pb.proposals["pr-out"]?.state === "bounced" && /scope/.test(pb.proposals["pr-out"].check ?? "") &&
      bounces.some((n) => n.from.itemId === "pr-out" && n.by === "room") &&
      VO.messages.some((m) => m.t === "op" && m.by === "room" && m.op.op === "notice.add" && m.op.notice.from.itemId === "pr-out"),
    JSON.stringify({ p: pb.proposals["pr-out"], bounces }),
  );
  check(
    "9v-f clean proposal is open, duplicate is bounced",
    pb.proposals["pr-ok"]?.state === "open" && pb.proposals["pr-ok"].check === null &&
      pb.proposals["pr-dup"]?.state === "bounced" && /duplicate/.test(pb.proposals["pr-dup"].check ?? "") &&
      bounces.some((n) => n.from.itemId === "pr-dup"),
    JSON.stringify([pb.proposals["pr-ok"], pb.proposals["pr-dup"]]),
  );

  // Approve the contract proposal: Decision plus must-review on fe and be, nothing on other.
  op(VX, { op: "proposal.resolve", id: "pr-ok", outcome: "approved", why: "not mine" });
  const xRes = await refusedOn(VX, "proposal.resolve", "pr-ok");
  op(VC, { op: "proposal.resolve", id: "pr-ok", outcome: "approved", why: "the quote needs an amount" });
  const decMsg = await echo(VO, (o, by) => o.op === "decision.add" && o.decision.proposalId === "pr-ok" && by === "room", "decision");
  await settle(VC, "v3-root");
  const ab = boardOf(VO);
  const mustReview = Object.values(ab.notices).filter((n) => n.kind === "must-review");
  const dec = decMsg.op.decision;
  check(
    "9v-g approving a contract proposal adds a Decision (who, why) and must-review on front-end and back-end cards only",
    !!xRes.reason && ab.proposals["pr-ok"].state === "approved" && dec.by === cre.id && dec.why === "the quote needs an amount" && dec.outcome === "approved" &&
      mustReview.length === 2 && mustReview.some((n) => n.to === "v3-fe") && mustReview.some((n) => n.to === "v3-be") &&
      !mustReview.some((n) => n.to === "v3-other" || n.to === "v3-root") && mustReview.every((n) => n.from.decisionId === dec.id),
    JSON.stringify({ dec, mustReview }),
  );

  // Notice state: only the target card's driver or creator.
  const feNotice = mustReview.find((n) => n.to === "v3-fe");
  const beNotice = mustReview.find((n) => n.to === "v3-be");
  // Must-review gate: while the notice is new, its card may not be marked done and the notice may not be skipped.
  const doneBy = (by) => ({ as: "done", reason: null, summary: "finished", by, at: "2026-12-15T00:00:03Z" });
  op(VA, { op: "card.patch", id: "v3-fe", patch: { closed: doneBy(asg.id) } });
  const gateDone = await VA.waitFor((m) => m.t === "refused" && m.op === "card.patch" && m.id === "v3-fe" && /must-review/.test(m.reason), "done refused by the gate");
  op(VA, { op: "notice.state", id: feNotice.id, state: "skipped" });
  const gateSkip = await refusedOn(VA, "notice.state", feNotice.id);
  op(VC, { op: "notice.state", id: beNotice.id, state: "skipped" });
  const gateSkipCreator = await refusedOn(VC, "notice.state", beNotice.id);
  check(
    "9v-g2 a new must-review notice blocks done and cannot be skipped, even by the driver or creator",
    /must-review/.test(gateDone.reason ?? "") && /not skipped/.test(gateSkip.reason ?? "") && /not skipped/.test(gateSkipCreator.reason ?? "") &&
      boardOf(VO).cards["v3-fe"].closed === null && boardOf(VO).notices[feNotice.id].state === "new" && boardOf(VO).notices[beNotice.id].state === "new",
    JSON.stringify([gateDone, gateSkip, gateSkipCreator]),
  );
  op(VX, { op: "notice.state", id: beNotice.id, state: "pulled" });
  const xNs = await refusedOn(VX, "notice.state", beNotice.id);
  op(VA, { op: "notice.state", id: feNotice.id, state: "pulled" });
  await echo(VA, (o) => o.op === "notice.state" && o.id === feNotice.id, "assignee pulls");
  check("9v-h notice state changes only by the card's driver or creator", !!xNs.reason && boardOf(VA).notices[feNotice.id].state === "pulled", JSON.stringify(xNs));
  // Once pulled, the card may be marked done (then reopened so the later checks see an open card).
  op(VA, { op: "card.patch", id: "v3-fe", patch: { closed: doneBy(asg.id) } });
  await echo(VO, (o) => o.op === "card.patch" && o.id === "v3-fe" && o.patch.closed?.as === "done", "fe done after pull");
  op(VA, { op: "card.patch", id: "v3-fe", patch: { closed: null } });
  await echo(VO, (o) => o.op === "card.patch" && o.id === "v3-fe" && o.patch.closed === null, "fe reopened");
  check("9v-h2 after the must-review notice is pulled the card can be marked done", boardOf(VO).cards["v3-fe"].closed === null);

  // Maps: heads-up on a plain edit, room proposal on a contract change, malformed item refused.
  const mi = (id, extra = {}) => ({
    id, parentId: null, title: `Page ${id}`, url: `https://www.notion.so/${id}`, kind: "page", summary: "One line.", editedAt: "2026-12-01",
    contracts: ["POST /quotes", "POST /quotes > amount"], contentId: null, hash: null, duplicateOf: null,
    ingested: { by: cre.id, model: "test-model", at: "2026-12-15T00:00:00Z" }, ...extra,
  });
  op(VC, {
    op: "map.put",
    map: { id: "m1", by: cre.id, source: "notion", title: "Spec", url: "https://www.notion.so/spec", refreshedAt: null, version: null, canonicalOf: null,
      items: { p1: mi("p1", { contentId: "raw-p1" }), p2: mi("p2") } },
  });
  await echo(VO, (o) => o.op === "map.put" && o.map.id === "m1", "map.put");
  op(VC, { op: "map.items", mapId: "m1", upsert: [mi("p1", { contentId: "raw-p1", editedAt: "2026-12-02", summary: "Edited." })], remove: [], refreshedAt: "2026-12-15T01:00:00Z", version: null });
  await echo(VO, (o) => o.op === "map.items" && o.upsert[0]?.editedAt === "2026-12-02", "map.items edit");
  await settle(VC, "v3-root");
  const hb = boardOf(VO);
  const heads = Object.values(hb.notices).filter((n) => n.kind === "heads-up" && n.from.itemId === "p1");
  check(
    "9v-i re-upsert with a new editedAt and the same contracts: heads-up only to cards whose scope covers the item",
    heads.length === 1 && heads[0].to === "v3-fe" && hb.maps.m1.items.p1.summary === "Edited." && hb.maps.m1.refreshedAt === "2026-12-15T01:00:00Z" &&
      !Object.values(hb.proposals).some((p) => p.by === "room"),
    JSON.stringify(heads),
  );
  op(VC, { op: "map.items", mapId: "m1", upsert: [mi("p1", { contentId: "raw-p1", editedAt: "2026-12-03", contracts: ["POST /quotes", "POST /quotes > currency"] })], remove: [] });
  const roomProp = await echo(VO, (o, by) => o.op === "proposal.add" && by === "room", "room proposal");
  const rp = roomProp.op.proposal;
  check(
    "9v-j changed contracts set: open room-made proposal with added and removed",
    rp.by === "room" && rp.from === null && rp.to === "v3-root" && rp.state === "open" && rp.target.kind === "contract" && rp.target.id === "m1/p1" &&
      JSON.stringify(rp.added) === '["POST /quotes > currency"]' && JSON.stringify(rp.removed) === '["POST /quotes > amount"]',
    JSON.stringify(rp),
  );
  op(VC, { op: "map.items", mapId: "m1", upsert: [mi("p3", { kind: "blob" })], remove: [] });
  const badItem = await refusedOn(VC, "map.items", "m1");
  op(VX, { op: "map.items", mapId: "m1", upsert: [mi("p4", { ingested: { by: oth.id, model: "m", at: "x" } })], remove: [] });
  const notAdder = await refusedOn(VX, "map.items", "m1");
  check(
    "9v-k malformed MapItem refused with a reason naming the field; non-adder map.items refused",
    /kind/.test(badItem.reason) && !boardOf(VO).maps.m1.items.p3 && !!notAdder.reason,
    JSON.stringify([badItem, notAdder]),
  );

  // Content route: the map adder may upload a content id a MapItem names; members may read it.
  const contentUrl = `${BASE}/rooms/${v3.id}/content/raw-p1`;
  const putAs = (member) =>
    fetch(contentUrl, { method: "PUT", headers: { Authorization: `Bearer ${v3.secret}`, "X-Member-Id": member, "Content-Type": "application/octet-stream" }, body: "encrypted-bytes" });
  const putOther = await putAs(oth.id);
  const putAdder = await putAs(cre.id);
  const getOther = await fetch(contentUrl, { headers: { Authorization: `Bearer ${v3.secret}`, "X-Member-Id": oth.id } });
  const unnamed = await fetch(`${BASE}/rooms/${v3.id}/content/raw-nope`, {
    method: "PUT", headers: { Authorization: `Bearer ${v3.secret}`, "X-Member-Id": cre.id }, body: "x",
  });
  check(
    "9v-l map adder uploads a MapItem content id, others may read but not write, unnamed ids are 404",
    putOther.status === 403 && putAdder.status === 204 && getOther.status === 200 && (await getOther.text()) === "encrypted-bytes" && unnamed.status === 404,
    `${putOther.status} ${putAdder.status} ${getOther.status} ${unnamed.status}`,
  );

  // 9w. Member identity with sign-in off: the first hello binds a member id to its install secret.
  const impostorHello = async (member, secret) => {
    const c = connect(v3.id, v3.secret);
    await c.opened;
    c.send({ t: "hello", member, protocolVersion: PROTOCOL_VERSION, ...(secret ? { secret } : {}) });
    const refused = await c.waitFor((m) => m.t === "refused" && m.op === "hello", "hello refused").catch(() => null);
    return { refused, closed: await c.waitClosed(), snapshot: c.messages.some((m) => m.t === "snapshot") };
  };
  const wrongSecret = await impostorHello({ ...asg, name: "Not Asa" }, memberSecret("someone-else"));
  const noSecret = await impostorHello({ ...asg, name: "Not Asa" }, null);
  const asaAgain = await join(v3.id, v3.secret, asg);
  asaAgain.ws.close();
  check(
    "9w-a a hello that claims a joined member id with another secret, or none, is refused and closed (4403); the real install rejoins",
    [wrongSecret, noSecret].every((r) => r.refused?.id === asg.id && /another install/.test(r.refused.reason) && r.closed?.code === 4403 && !r.snapshot) &&
      boardOf(VO).members[asg.id].name === "Asa" && asaAgain.snapshot.board.members[asg.id].name === "Asa",
    JSON.stringify({ wrongSecret, noSecret }),
  );

  // 9w-r. A member who lost their member secret: only the board owner may reset the binding; the next hello binds the new secret.
  const lost = { id: "v3-lost", name: "Lou", color: "#555555" };
  const lostOld = await join(v3.id, v3.secret, lost);
  lostOld.ws.close();
  await lostOld.waitClosed();
  const newSecret = memberSecret("v3-lost-new-install");
  const beforeReset = await impostorHello(lost, newSecret);
  op(VX, { op: "member.reset", id: lost.id });
  const nonOwnerReset = await refusedOn(VX, "member.reset", lost.id);
  const stillRefused = await impostorHello(lost, newSecret);
  op(VO, { op: "member.reset", id: lost.id });
  const resetSeen = await VC.waitFor((m) => m.t === "op" && m.op.op === "member.reset" && m.op.id === lost.id, "member.reset broadcast").catch(() => null);
  const lostNew = connect(v3.id, v3.secret);
  await lostNew.opened;
  lostNew.send({ t: "hello", member: lost, protocolVersion: PROTOCOL_VERSION, secret: newSecret });
  const rebound = await lostNew.waitFor((m) => m.t === "snapshot", "snapshot after reset").catch(() => null);
  lostNew.ws.close();
  await lostNew.waitClosed();
  const oldAfter = await impostorHello(lost, memberSecret(lost.id));
  check(
    "9w-r owner resets a member's identity (non-owner refused); the next hello binds the new secret and the old secret is then refused",
    !!beforeReset.refused && !!stillRefused.refused && /only the board owner/.test(nonOwnerReset.reason) && !!resetSeen && !!rebound &&
      /another install/.test(oldAfter.refused?.reason ?? "") && oldAfter.closed?.code === 4403 && !oldAfter.snapshot,
    JSON.stringify({ beforeReset, stillRefused, nonOwnerReset, resetSeen: !!resetSeen, rebound: !!rebound, oldAfter }),
  );

  // Phase 0: a member who is not creator, assignee or board owner cannot close, launch (t3) or delete others' cards.
  const refusedCount = (c, name, id) => c.messages.filter((m) => m.t === "refused" && m.op === name && m.id === id).length;
  const patchBefore = refusedCount(VX, "card.patch", "v3-fe");
  op(VX, { op: "card.patch", id: "v3-fe", patch: { closed: { as: "done", reason: "", summary: "", by: oth.id, at: "2026-12-15T00:00:03Z" } } });
  op(VX, { op: "card.patch", id: "v3-fe", patch: { t3: { threadId: "t-otto", projectId: "p", title: "Otto's thread" } } });
  op(VX, { op: "card.del", id: "v3-be" });
  await VX.waitFor(() => refusedCount(VX, "card.patch", "v3-fe") >= patchBefore + 2, "close and t3 refused");
  const delBe = await refusedOn(VX, "card.del", "v3-be");
  const patchReasons = VX.messages.filter((m) => m.t === "refused" && m.op === "card.patch" && m.id === "v3-fe").slice(patchBefore).map((m) => m.reason);
  await settle(VC, "v3-root");
  const pz = boardOf(VO);
  check(
    "9w-b non-driver close and t3 patches and a delete of another member's card are refused; the cards do not change",
    patchReasons.length === 2 && patchReasons.every((r) => /creator or the assignee/.test(r)) && /creator or the board owner/.test(delBe.reason) &&
      pz.cards["v3-fe"].closed === null && pz.cards["v3-fe"].t3 === null && !!pz.cards["v3-be"],
    JSON.stringify({ patchReasons, delBe }),
  );

  // Gatekeeper on a Figma frame: regions with rectangles, near-duplicate and clash by word similarity on overlapping targets.
  const frameItem = (hash, extra = {}) => ({
    id: "f1", parentId: null, title: "Quote screen", url: "https://www.figma.com/design/K/Quote?node-id=1-10", kind: "frame", summary: "Quote form.",
    editedAt: `v-${hash[0]}`, contracts: [], contentId: null, hash, duplicateOf: null, ingested: { by: cre.id, model: "test-model", at: "2026-12-15T00:00:00Z" }, ...extra,
  });
  op(VC, {
    op: "map.put",
    map: { id: "m2", by: cre.id, source: "figma", title: "Quote flow", url: "https://www.figma.com/design/K/Quote", refreshedAt: null, version: "1", canonicalOf: null,
      items: { f1: frameItem("a".repeat(64)) } },
  });
  const region = (id, [x, y, w, h], cardId) => ({ id, mapId: "m2", frameId: "f1", x, y, w, h, label: id, cardId, endpoints: [], by: cre.id });
  op(VC, { op: "region.put", region: region("r-btn", [0.1, 0.5, 0.4, 0.2], "v3-fe") });
  op(VC, { op: "region.put", region: region("r-btn2", [0.3, 0.55, 0.3, 0.2], null) });
  op(VC, { op: "region.put", region: region("r-top", [0.1, 0.0, 0.8, 0.2], "v3-other") });
  const feScope = { regions: ["r-btn", "r-btn2", "r-top"], sources: ["m1/p1", "m2/f1"], endpoints: ["POST /quotes"] };
  op(VC, { op: "card.patch", id: "v3-fe", patch: { scope: feScope } });
  op(VC, { op: "card.patch", id: "v3-other", patch: { scope: { regions: ["r-top"], sources: ["m1/p2", "m2/f1"], endpoints: ["GET /users"] } } });
  await echo(VO, (o) => o.op === "card.patch" && o.id === "v3-other" && o.patch.scope, "frame scopes");
  const fp = (id, target, change) => ({ ...prop(id, { kind: "region", id: target }, change) });
  op(VA, { op: "proposal.add", proposal: fp("pr-round", "r-btn", "Make the quote button corners rounded") });
  op(VA, { op: "proposal.add", proposal: fp("pr-round2", "r-btn2", "Round the corners of the quote button") });
  op(VA, { op: "proposal.add", proposal: fp("pr-red", "r-btn", "Make the quote button red") });
  op(VA, { op: "proposal.add", proposal: fp("pr-vat", "r-btn", "Add a VAT line under the quote total") });
  await echo(VO, (o) => o.op === "proposal.add" && o.proposal.id === "pr-vat", "frame proposals");
  op(VC, { op: "proposal.resolve", id: "pr-vat", outcome: "rejected", why: "VAT is in the summary" });
  await echo(VO, (o, by) => o.op === "decision.add" && o.decision.proposalId === "pr-vat" && by === "room", "vat rejected");
  op(VA, { op: "proposal.add", proposal: fp("pr-vat2", "r-btn2", "Add VAT line beneath the quote total") });
  op(VA, { op: "proposal.add", proposal: fp("pr-vat3", "r-top", "Add a VAT line under the quote total") });
  await echo(VO, (o) => o.op === "proposal.add" && o.proposal.id === "pr-vat3", "vat proposals");
  await settle(VA, "v3-fe");
  const gk = boardOf(VO).proposals;
  check(
    "9w-c a reworded duplicate on an overlapping region bounces; an unrelated change on the same region is open",
    gk["pr-round"]?.state === "open" && gk["pr-round2"]?.state === "bounced" && /duplicate: proposal pr-round /.test(gk["pr-round2"].check ?? "") &&
      gk["pr-red"]?.state === "open" && gk["pr-red"].check === null,
    JSON.stringify([gk["pr-round"], gk["pr-round2"], gk["pr-red"]]),
  );
  check(
    "9w-d a reworded change that was rejected clashes on an overlapping target; the same text on a region that does not overlap passes",
    gk["pr-vat2"]?.state === "bounced" && /^clash/.test(gk["pr-vat2"].check ?? "") && gk["pr-vat3"]?.state === "open" && gk["pr-vat3"].check === null,
    JSON.stringify([gk["pr-vat2"], gk["pr-vat3"]]),
  );

  // Per-region Figma routing: changed-node bounds inside the button region reach only that region's card.
  const frameHeads = () => Object.values(boardOf(VO).notices).filter((n) => n.kind === "heads-up" && n.from.source === "m2" && n.from.itemId === "f1");
  const headsBefore = frameHeads().length;
  op(VC, { op: "map.items", mapId: "m2", upsert: [frameItem("b".repeat(64), { changed: [[0.2, 0.6, 0.1, 0.05]] })], remove: [] });
  await echo(VO, (o) => o.op === "map.items" && o.mapId === "m2" && o.upsert[0]?.hash?.startsWith("b"), "frame edit with bounds");
  await settle(VC, "v3-root");
  const routed = frameHeads().slice(headsBefore).map((n) => n.to);
  op(VC, { op: "map.items", mapId: "m2", upsert: [frameItem("c".repeat(64))], remove: [] });
  await echo(VO, (o) => o.op === "map.items" && o.mapId === "m2" && o.upsert[0]?.hash?.startsWith("c"), "frame edit without bounds");
  await settle(VC, "v3-root");
  const unrouted = frameHeads().slice(headsBefore + routed.length).map((n) => n.to).sort();
  op(VC, { op: "map.items", mapId: "m2", upsert: [frameItem("d".repeat(64), { changed: [[0.2, 0.6, 2, 0.05]] })], remove: [] });
  const badRect = await refusedOn(VC, "map.items", "m2");
  check(
    "9w-e a frame edit with changed-node bounds sends a heads-up only to the card whose region meets them; without bounds every region's card hears",
    JSON.stringify(routed) === '["v3-fe"]' && JSON.stringify(unrouted) === '["v3-fe","v3-other"]' && /changed/.test(badRect.reason) &&
      JSON.stringify(boardOf(VO).maps.m2.items.f1.changed ?? null) === "null",
    JSON.stringify({ routed, unrouted, badRect }),
  );

  // Ledger: validation, confirm accept and reject, reversed decision.
  const proof = (quote) => ({ quote, author: "Dana", at: "2026-12-10", url: "https://www.figma.com/file/abc", source: "figma", attachment: null, frameId: null, crop: null });
  const li = (id, extra = {}) => ({
    id, ask: proof(`Question ${id}`), state: "open", flags: [], candidates: [], ownerId: null, ownerLeft: null, raisedBy: "Dana", answer: null, regionId: null,
    scope: ["v3-fe"], closedInSource: false, decisionId: null, ingested: { by: oth.id, model: "test-model", at: "2026-12-15T00:00:00Z" }, ...extra,
  });
  const answer = (sure) => ({ ...proof("Yes, do it"), why: "Dana said yes", sure, left: "" });
  op(VX, { op: "ledger.put", items: [li("L-bad", { state: "bogus" })], remove: [] });
  const badLedger = await refusedOn(VX, "ledger.put", null);
  op(VX, { op: "ledger.put", items: [li("L1"), li("L2", { state: "answered", answer: answer(false) }), li("L3", { state: "answered", answer: answer(true) })], remove: [] });
  await echo(VO, (o) => o.op === "ledger.put" && o.items.length === 3, "ledger.put");
  const openFe = openItemsFor(boardOf(VO), "v3-fe").map((l) => l.id).sort();
  op(VC, { op: "ledger.confirm", id: "L2", accept: true });
  const confDec = await echo(VO, (o, by) => o.op === "decision.add" && o.decision.ledgerId === "L2" && by === "room", "confirm decision");
  op(VC, { op: "ledger.confirm", id: "L3", accept: false });
  await echo(VO, (o) => o.op === "ledger.confirm" && o.id === "L3", "reject");
  const lb = boardOf(VO);
  check("9v-m ledger.put refuses a malformed item with the field name", /items\[0\]: bad state/.test(badLedger.reason) && !lb.ledger["L-bad"], JSON.stringify(badLedger));
  check(
    "9v-n ledger.confirm accept gives confirmed plus a Decision; reject returns to open without the answer",
    lb.ledger.L2.state === "confirmed" && confDec.op.decision.outcome === "confirmed" && confDec.op.decision.by === cre.id &&
      lb.ledger.L3.state === "open" && lb.ledger.L3.answer === null,
    JSON.stringify({ L2: lb.ledger.L2.state, L3: lb.ledger.L3, dec: confDec.op.decision }),
  );
  check("9v-o openItemsFor lists open and unsure-answered items for the card", JSON.stringify(openFe) === '["L1","L2"]', JSON.stringify(openFe));
  op(VX, { op: "ledger.put", items: [li("L4", { state: "answered", answer: answer(true), flags: ["reversed"], decisionId: dec.id })], remove: [] });
  const revDec = await echo(VO, (o, by) => o.op === "decision.add" && o.decision.id === dec.id && o.decision.possiblyReversedBy !== null && by === "room", "reversed decision");
  await settle(VC, "v3-root");
  const reversed = Object.values(boardOf(VO).notices).filter((n) => n.kind === "reversed");
  check(
    "9v-p a reversing ledger item marks the decision and notifies only cards that pulled it",
    revDec.op.decision.possiblyReversedBy === "L4" && boardOf(VO).decisions[dec.id].possiblyReversedBy === "L4" && reversed.length === 1 && reversed[0].to === "v3-fe",
    JSON.stringify(reversed),
  );

  // Derived values on a board built through real ops.
  const pr = (number, state, files) => ({ number, url: `https://github.com/o/r/pull/${number}`, title: null, state, review: null, files });
  op(VA, { op: "card.patch", id: "v3-fe", patch: { facts: v3facts([pr(1, "open", ["src/api/quotes.ts", "src/ui/form.tsx"])]) } });
  op(VC, { op: "card.patch", id: "v3-be", patch: { facts: v3facts([pr(2, "open", ["src/api/quotes.ts", "src/db.ts"])]) } });
  await echo(VO, (o) => o.op === "card.patch" && o.id === "v3-be" && o.patch.facts, "be facts");
  await settle(VA, "v3-fe");
  const col1 = collisionsOf(boardOf(VO));
  op(VC, { op: "card.patch", id: "v3-be", patch: { facts: v3facts([pr(2, "merged", ["src/api/quotes.ts", "src/db.ts"])]) } });
  await echo(VO, (o) => o.op === "card.patch" && o.id === "v3-be" && o.patch.facts?.pullRequests[0].state === "merged", "be merged");
  const col2 = collisionsOf(boardOf(VO));
  check(
    "9v-q collisionsOf finds two open cards sharing a file in open PRs, and clears when one merges",
    JSON.stringify(col1) === JSON.stringify([{ a: "v3-be", b: "v3-fe", files: ["src/api/quotes.ts"] }]) && col2.length === 0,
    JSON.stringify({ col1, col2 }),
  );
  // Work with no pull request: the branch's own changed files collide too.
  op(VA, { op: "card.patch", id: "v3-fe", patch: { facts: { ...v3facts([]), files: ["docs/pricing.md", "src/ui/form.tsx"] } } });
  op(VC, { op: "card.patch", id: "v3-be", patch: { facts: { ...v3facts([]), files: ["docs/pricing.md"] } } });
  await echo(VO, (o) => o.op === "card.patch" && o.id === "v3-be" && Array.isArray(o.patch.facts?.files), "be branch files");
  await settle(VA, "v3-fe");
  const col3 = collisionsOf(boardOf(VO));
  check(
    "9v-q2 collisionsOf finds two branches with no pull request that changed the same file",
    JSON.stringify(col3) === JSON.stringify([{ a: "v3-be", b: "v3-fe", files: ["docs/pricing.md"] }]),
    JSON.stringify(col3),
  );
  op(VA, { op: "card.patch", id: "v3-fe", patch: { facts: v3facts([]) } });
  op(VC, { op: "card.patch", id: "v3-be", patch: { facts: v3facts([]) } });
  await echo(VO, (o) => o.op === "card.patch" && o.id === "v3-be" && o.patch.facts && !o.patch.facts.files, "be files cleared");
  await settle(VA, "v3-fe");
  const closed = (as) => ({ as, reason: null, summary: null, by: cre.id, at: "2026-12-15T00:00:03Z" });
  op(VC, { op: "card.patch", id: "v3-other", patch: { closed: closed("done") } });
  op(VC, { op: "card.patch", id: "v3-be", patch: { closed: closed("dropped") } });
  await echo(VO, (o) => o.op === "card.patch" && o.id === "v3-be" && o.patch.closed, "be dropped");
  const roll = rollupOf(boardOf(VO), "v3-root");
  check("9v-r rollupOf counts done over children that are not dropped", roll.done === 1 && roll.total === 2, JSON.stringify(roll));

  // History reaches the cap without closing the socket.
  const H = await join(v3.id, v3.secret, cre);
  openSockets.push(H);
  op(H, { op: "card.add", card: tcard("v3-hist", cre.id, null) });
  for (let i = 0; i < 52; i++) {
    const prs = Array.from({ length: 10 }, (_, k) => pr(1000 + i * 10 + k, "open", []));
    op(H, { op: "card.patch", id: "v3-hist", patch: { facts: v3facts(prs) } });
    await echo(H, (o) => o.op === "card.patch" && o.id === "v3-hist" && o.patch.facts?.pullRequests[0].number === 1000 + i * 10, `history patch ${i}`);
  }
  await settle(H, "v3-hist");
  const H2 = await join(v3.id, v3.secret, own);
  openSockets.push(H2);
  const hist = H2.snapshot.board.history;
  check(
    "9v-s history reaches the cap of 500 without closing the socket",
    H.closed === null && hist.length === 500 && hist[hist.length - 1].id >= 520 && hist[0].id === hist[hist.length - 1].id - 499,
    `closed=${JSON.stringify(H.closed)} len=${hist.length} first=${hist[0]?.id} last=${hist[hist.length - 1]?.id}`,
  );
  H.ws.close();
  H2.ws.close();

  // A v2 client is refused with "update required".
  const v2 = connect(v3.id, v3.secret);
  openSockets.push(v2);
  await v2.opened;
  v2.send({ t: "hello", member: oth, protocolVersion: 2 });
  const v2Closed = await v2.waitClosed();
  check("9v-t a v2 client is refused with update required", PROTOCOL_VERSION === 3 && v2Closed?.code === 4426 && v2Closed?.reason === "update required", JSON.stringify(v2Closed));

  // A member leaves: their open ledger items go to the lead (the board owner) to reassign; settled ones stay.
  op(VX, { op: "ledger.put", items: [li("L5", { ownerId: oth.id }), li("L6", { ownerId: oth.id, state: "answered", answer: answer(true) })], remove: [] });
  await echo(VO, (o) => o.op === "ledger.put" && o.items.some((i) => i.id === "L5"), "owned items");
  op(VC, { op: "member.leave", id: oth.id });
  const leaveOther = await refusedOn(VC, "member.leave", oth.id);
  op(VO, { op: "member.leave", id: own.id });
  const leaveLead = await refusedOn(VO, "member.leave", own.id);
  op(VX, { op: "member.leave", id: oth.id });
  await echo(VO, (o) => o.op === "member.leave" && o.id === oth.id, "member.leave");
  const lv = boardOf(VO);
  op(VO, { op: "ledger.owner", id: "L5", ownerId: oth.id });
  const ownToLeft = await refusedOn(VO, "ledger.owner", "L5");
  op(VO, { op: "ledger.owner", id: "L5", ownerId: cre.id });
  await echo(VC, (o) => o.op === "ledger.owner" && o.id === "L5", "reassigned");
  const re = boardOf(VC);
  check(
    "9v-u member.leave: only yourself, never the lead; open items go to the lead marked with who left; the lead reassigns to a member who stayed",
    /only leave yourself/.test(leaveOther.reason) && /owner cannot leave/.test(leaveLead.reason) && JSON.stringify(lv.left) === JSON.stringify([oth.id]) && Boolean(lv.members[oth.id]) &&
      lv.ledger.L5.ownerId === own.id && lv.ledger.L5.ownerLeft === oth.id && lv.ledger.L6.ownerId === oth.id && lv.ledger.L6.ownerLeft === null &&
      /not a member/.test(ownToLeft.reason) && re.ledger.L5.ownerId === cre.id && re.ledger.L5.ownerLeft === null,
    JSON.stringify({ left: lv.left, L5: [lv.ledger.L5.ownerId, lv.ledger.L5.ownerLeft], L6: [lv.ledger.L6.ownerId, lv.ledger.L6.ownerLeft], r: [leaveOther.reason, leaveLead.reason, ownToLeft.reason] }),
  );
  VX.ws.close();
  const VX2 = await join(v3.id, v3.secret, oth);
  check("9v-v a member who left and joins again is a member again", !(VX2.snapshot.board.left ?? []).includes(oth.id), JSON.stringify(VX2.snapshot.board.left));
  for (const c of [VO, VC, VA, VX2]) c.ws.close();

  // 9k. Board creation flood rate limit (CREATE_ROOM_LIMITER: 20 per 60s per client address)
  const floodStatuses = [];
  for (let i = 0; i < 25; i++) {
    const r = await fetch(`${BASE}/rooms`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ name: `Flood ${i}` }),
    });
    floodStatuses.push(r.status);
  }
  check(
    "9k POST /rooms flood triggers 429 rate limit",
    floodStatuses.includes(200) && floodStatuses.includes(429),
    `200s=${floodStatuses.filter((s) => s === 200).length} 429s=${floodStatuses.filter((s) => s === 429).length}`,
  );

  // ---- 10. Hosted mode: sign-in, verified identity, free allowance, idle cleanup, migration, self-host ----
  const selfHostCfg = await (await fetch(`${BASE}/config`)).json();
  check(
    "10a self-host config disables sign-in, limits, and idle cleanup",
    selfHostCfg.authRequired === false && selfHostCfg.limitsEnabled === false && selfHostCfg.idleCleanupEnabled === false,
    JSON.stringify(selfHostCfg),
  );

  // Start a local fake GitHub OAuth server so hosted sign-in is exercised end-to-end.
  const ghCodes = new Map();
  let ghActiveUser = { id: 10042, login: "ava-gh", name: "Ava Chen" };
  const fakeGh = http.createServer(async (req, res) => {
    const u = new URL(req.url, "http://127.0.0.1");
    if (u.pathname === "/login/oauth/authorize" && req.method === "GET") {
      const cb = new URL(u.searchParams.get("redirect_uri"));
      const code = `gh_code_${Math.random().toString(36).slice(2)}`;
      ghCodes.set(code, { ...ghActiveUser });
      cb.searchParams.set("code", code);
      cb.searchParams.set("state", u.searchParams.get("state") ?? "");
      res.writeHead(302, { Location: cb.toString() });
      res.end();
      return;
    }
    if (u.pathname === "/login/oauth/access_token" && req.method === "POST") {
      const chunks = [];
      for await (const ch of req) chunks.push(ch);
      const params = new URLSearchParams(Buffer.concat(chunks).toString("utf8"));
      const code = params.get("code") ?? "";
      const user = ghCodes.get(code);
      if (!user) {
        res.writeHead(400, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ error: "bad_verification_code" }));
        return;
      }
      ghCodes.delete(code);
      const tok = `gho_tok_${code}`;
      ghCodes.set(tok, user);
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ access_token: tok, token_type: "bearer", scope: "read:user" }));
      return;
    }
    if (u.pathname === "/user" && req.method === "GET") {
      const tok = (req.headers.authorization ?? "").replace(/^Bearer\s+/, "");
      const user = ghCodes.get(tok);
      if (!user) {
        res.writeHead(401, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ message: "Bad credentials" }));
        return;
      }
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify(user));
      return;
    }
    res.writeHead(404);
    res.end("not found");
  });
  await new Promise((r) => fakeGh.listen(0, "127.0.0.1", r));
  const ghOrigin = `http://127.0.0.1:${fakeGh.address().port}`;

  const hostedPersistDir = mkdtempSync(path.join(tmpdir(), "collabcore-hosted-"));
  const hostedVars = {
    AUTH_GITHUB_CLIENT_ID: "test_gh_client_id",
    AUTH_GITHUB_CLIENT_SECRET: "test_gh_client_secret",
    AUTH_SESSION_SECRET: "test_session_secret_0123456789abcdef",
    AUTH_GITHUB_AUTHORIZE_URL: `${ghOrigin}/login/oauth/authorize`,
    AUTH_GITHUB_TOKEN_URL: `${ghOrigin}/login/oauth/access_token`,
    AUTH_GITHUB_USER_URL: `${ghOrigin}/user`,
    LIMIT_FREE_STORED_BOARDS: "2",
    LIMIT_FREE_DIRECT_BOARDS: "2",
    LIMIT_FREE_STORAGE_BYTES: "4096",
    IDLE_WARN_SECONDS: "2",
    IDLE_EXPIRE_SECONDS: "6",
  };
  try {
    // Restart on the SAME persistDir in hosted mode (service/wrangler.jsonc) to prove migration preserves existing boards.
    await stopWrangler();
    startWrangler({ config: "service/wrangler.jsonc", persistDir, vars: hostedVars });
    await waitForHealth();

    // 10b. Hosted /config + migration of pre-existing board (from section 1/5) without data loss
    const hostedCfg = await (await fetch(`${BASE}/config`)).json();
    check(
      "10b hosted config enables sign-in, limits, and idle cleanup",
      hostedCfg.authRequired === true &&
        hostedCfg.authProvider === "github" &&
        hostedCfg.authConfigured === true &&
        hostedCfg.limitsEnabled === true &&
        hostedCfg.idleCleanupEnabled === true &&
        hostedCfg.limits.maxStoredBoards === 2,
      JSON.stringify(hostedCfg),
    );

    const migrated = await join(id, secret, alice);
    openSockets.push(migrated);
    check(
      "10c pre-migration board opens after hosted upgrade with cards intact",
      migrated.snapshot.board.name === "Renamed" &&
        migrated.snapshot.board.cards["c1"]?.kind === "thread" &&
        typeof migrated.snapshot.expiry?.expiresAt === "number",
      JSON.stringify({ name: migrated.snapshot.board.name, c1: migrated.snapshot.board.cards["c1"]?.kind, expiry: migrated.snapshot.expiry }),
    );
    migrated.ws.close();

    // 10c-v3. The v3 board reloads from storage after the restart with its new records intact.
    const v3Back = await join(v3.id, v3.secret, own);
    openSockets.push(v3Back);
    const vb = v3Back.snapshot.board;
    check(
      "10c-v3 v3 board reloads owner, project, maps with items, proposals, decisions, notices and ledger; nothing falls into wires",
      vb.ownerId === own.id && vb.project?.id === "proj-1" && vb.maps.m1?.items.p1?.editedAt === "2026-12-03" && Object.keys(vb.maps.m1.items).length === 2 &&
        vb.proposals["pr-ok"]?.state === "approved" && vb.decisions[dec.id]?.possiblyReversedBy === "L4" && vb.ledger.L2?.state === "confirmed" &&
        Object.keys(vb.notices).length > 0 && Object.keys(vb.wires).length === 0 && vb.cards["v3-fe"]?.assigneeId === asg.id,
      JSON.stringify({ ownerId: vb.ownerId, project: vb.project, wires: vb.wires, items: Object.keys(vb.maps.m1?.items ?? {}) }),
    );
    v3Back.ws.close();

    // Switch to a clean hosted persistDir (free of 9k's IP flood rate-limit state) for hosted auth/limits/expiry tests.
    await stopWrangler();
    startWrangler({ config: "service/wrangler.jsonc", persistDir: hostedPersistDir, vars: hostedVars });
    await waitForHealth();

    const hostedIp = {};

    // 10d. Anonymous POST /rooms refused with 401 auth_required; non-loopback /auth/start refused
    const anonCreate = await fetch(`${BASE}/rooms`, {
      method: "POST",
      headers: { "Content-Type": "application/json", ...hostedIp },
      body: JSON.stringify({ name: "Anon board" }),
    });
    const anonBody = await anonCreate.json();
    const badRedirect = await fetch(`${BASE}/auth/start?redirect_uri=https://evil.example/callback&client_state=0123456789abcdef`);
    check(
      "10d anonymous POST /rooms refused (401) and non-loopback redirect rejected (400)",
      anonCreate.status === 401 && anonBody.error === "auth_required" && badRedirect.status === 400,
      `anon=${anonCreate.status}:${anonBody.error} badRedirect=${badRedirect.status}`,
    );

    // 10e. Complete real GitHub OAuth flow via /auth/start -> fake GitHub -> /auth/callback -> /auth/exchange
    async function signInAs(user) {
      ghActiveUser = user;
      const clientState = `state_${Math.random().toString(36).slice(2)}_${Date.now()}`;
      const startRes = await fetch(
        `${BASE}/auth/start?redirect_uri=${encodeURIComponent("http://127.0.0.1:45555/callback")}&client_state=${encodeURIComponent(clientState)}`,
        { redirect: "manual" },
      );
      if (startRes.status !== 302) throw new Error(`auth/start ${startRes.status}`);
      const ghRes = await fetch(startRes.headers.get("location"), { redirect: "manual" });
      if (ghRes.status !== 302) throw new Error(`gh authorize ${ghRes.status}`);
      const cbRes = await fetch(ghRes.headers.get("location"), { redirect: "manual" });
      if (cbRes.status !== 302) throw new Error(`auth/callback ${cbRes.status}`);
      const loopbackUrl = new URL(cbRes.headers.get("location"));
      if (loopbackUrl.searchParams.get("state") !== clientState) throw new Error("state mismatch");
      const exchangeCode = loopbackUrl.searchParams.get("code");
      const exRes = await fetch(`${BASE}/auth/exchange`, {
        method: "POST",
        headers: { "Content-Type": "application/json", ...hostedIp },
        body: JSON.stringify({ code: exchangeCode, state: clientState }),
      });
      if (exRes.status !== 200) throw new Error(`auth/exchange ${exRes.status}`);
      return exRes.json();
    }

    const avaSession = await signInAs({ id: 10042, login: "ava-gh", name: "Ava Chen" });
    check(
      "10e GitHub OAuth flow mints signed session token with verified account",
      typeof avaSession.token === "string" &&
        avaSession.token.startsWith("cc1.") &&
        avaSession.account.id === "github:10042" &&
        avaSession.account.name === "Ava Chen" &&
        avaSession.account.login === "ava-gh",
      JSON.stringify(avaSession.account),
    );

    // 10f. Signed-in create works; member identity comes from sign-in (spoofed claim ignored); unsigned joiner works
    const stored1Res = await fetch(`${BASE}/rooms`, {
      method: "POST",
      headers: { "Content-Type": "application/json", Authorization: `Bearer ${avaSession.token}`, ...hostedIp },
      body: JSON.stringify({ name: "Stored 1", sharingMode: "stored" }),
    });
    const stored1 = await stored1Res.json();
    const avaWs = connect(stored1.id, stored1.secret, { accountToken: avaSession.token });
    openSockets.push(avaWs);
    await avaWs.opened;
    // Try to claim a fake name and fake id; server must enforce verified GitHub identity.
    avaWs.send({ t: "hello", member: { id: "spoof-id", name: "Not Ava", color: "#5ec2b7" }, protocolVersion: PROTOCOL_VERSION });
    const avaSnap = await avaWs.waitFor((m) => m.t === "snapshot", "ava snapshot");
    const verifiedMember = avaSnap.board.members["github:10042"];
    // Try spoofing rename via member.put
    avaWs.send({ t: "op", op: { op: "member.put", member: { id: "github:10042", name: "Fake Name", color: "#5ec2b7" } } });
    // Unsigned joiner by invite link works without sign-in, and cannot spoof github:* ID
    const spoofJoin = connect(stored1.id, stored1.secret);
    openSockets.push(spoofJoin);
    await spoofJoin.opened;
    spoofJoin.send({ t: "hello", member: { id: "github:99999", name: "Impostor", color: "#888" }, protocolVersion: PROTOCOL_VERSION });
    const spoofClose = await spoofJoin.closedPromise;
    const guestJoin = await join(stored1.id, stored1.secret, { id: "guest-1", name: "Guest Ben", color: "#c9956b" });
    openSockets.push(guestJoin);
    check(
      "10f verified identity enforced from sign-in, spoof refused, unsigned invite join works",
      stored1Res.status === 200 &&
        verifiedMember?.name === "Ava Chen" &&
        verifiedMember?.handle === "ava-gh" &&
        verifiedMember?.verified === true &&
        !avaSnap.board.members["spoof-id"] &&
        spoofClose.code === 4400 &&
        guestJoin.snapshot.board.members["github:10042"]?.name === "Ava Chen" &&
        guestJoin.snapshot.board.members["guest-1"]?.verified === undefined,
      JSON.stringify({ verifiedMember, spoofClose }),
    );
    guestJoin.ws.close();

    // 10g. Free allowance enforced: stored boards capped at 2, direct/none capped at 2, upgrade none->stored capped
    const stored2Res = await fetch(`${BASE}/rooms`, {
      method: "POST",
      headers: { "Content-Type": "application/json", Authorization: `Bearer ${avaSession.token}`, ...hostedIp },
      body: JSON.stringify({ name: "Stored 2", sharingMode: "stored" }),
    });
    const stored2 = await stored2Res.json();
    const stored3Res = await fetch(`${BASE}/rooms`, {
      method: "POST",
      headers: { "Content-Type": "application/json", Authorization: `Bearer ${avaSession.token}`, ...hostedIp },
      body: JSON.stringify({ name: "Stored 3", sharingMode: "stored" }),
    });
    const stored3Body = await stored3Res.json();
    const direct1Res = await fetch(`${BASE}/rooms`, {
      method: "POST",
      headers: { "Content-Type": "application/json", Authorization: `Bearer ${avaSession.token}`, ...hostedIp },
      body: JSON.stringify({ name: "Direct 1", sharingMode: "direct" }),
    });
    const none1Res = await fetch(`${BASE}/rooms`, {
      method: "POST",
      headers: { "Content-Type": "application/json", Authorization: `Bearer ${avaSession.token}`, ...hostedIp },
      body: JSON.stringify({ name: "None 1", sharingMode: "none" }),
    });
    const none1 = await none1Res.json();
    const direct3Res = await fetch(`${BASE}/rooms`, {
      method: "POST",
      headers: { "Content-Type": "application/json", Authorization: `Bearer ${avaSession.token}`, ...hostedIp },
      body: JSON.stringify({ name: "Direct 3", sharingMode: "direct" }),
    });
    const direct3Body = await direct3Res.json();
    // Try upgrading none1 to stored while at stored cap -> server must refuse with {t:"error"}
    const noneWs = connect(none1.id, none1.secret, { accountToken: avaSession.token });
    openSockets.push(noneWs);
    await noneWs.opened;
    noneWs.send({ t: "hello", member: { id: "github:10042", name: "Ava Chen", color: "#5ec2b7" }, protocolVersion: PROTOCOL_VERSION });
    await noneWs.waitFor((m) => m.t === "snapshot", "none snapshot");
    noneWs.send({ t: "op", op: { op: "board.sharing", mode: "stored" } });
    const upgradeErr = await noneWs.waitFor((m) => m.t === "error", "upgrade error");
    noneWs.ws.close();
    check(
      "10g free board caps enforced (stored cap, direct cap, none->stored upgrade cap)",
      stored2Res.status === 200 &&
        stored3Res.status === 403 &&
        stored3Body.error === "stored_board_limit_reached" &&
        direct1Res.status === 200 &&
        none1Res.status === 200 &&
        direct3Res.status === 403 &&
        direct3Body.error === "direct_board_limit_reached" &&
        upgradeErr.code === "stored_board_limit_reached",
      JSON.stringify({ s3: stored3Body.error, d3: direct3Body.error, upg: upgradeErr.code }),
    );

    // 10h. Cross-board account storage limit enforced (4096 B across stored1 + stored2) + delete frees quota
    const stored2Ws = connect(stored2.id, stored2.secret, { accountToken: avaSession.token });
    openSockets.push(stored2Ws);
    await stored2Ws.opened;
    stored2Ws.send({ t: "hello", member: { id: "github:10042", name: "Ava Chen", color: "#5ec2b7" }, protocolVersion: PROTOCOL_VERSION });
    await stored2Ws.waitFor((m) => m.t === "snapshot", "stored2 snapshot");
    // Add thread + file context items to stored1 and stored2
    avaWs.send({
      t: "op",
      op: {
        op: "card.add",
        card: {
          id: "t1",
          kind: "thread",
          x: 0,
          y: 0,
          updatedAt: "2026-12-06T00:00:00Z",
          ownerId: "github:10042",
          parentId: null,
          title: "File test",
          goal: "",
          t3: null,
          facts: null,
          closed: null,
        },
      },
    });
    await avaWs.waitFor((m) => m.t === "op" && m.op.op === "card.add", "t1 card.add");
    avaWs.send({
      t: "op",
      op: {
        op: "context.add",
        item: { id: "f1", kind: "file", name: "a.bin", size: 2500, addedBy: "github:10042", at: "2026-12-06T00:00:00Z", scope: { kind: "thread", cardId: "t1" } },
      },
    });
    await avaWs.waitFor((m) => m.t === "op" && m.op.op === "context.add", "f1 context.add");
    const put1 = await fetch(`${BASE}/rooms/${stored1.id}/content/f1`, {
      method: "PUT",
      headers: { Authorization: `Bearer ${stored1.secret}`, "X-Member-Id": "github:10042" },
      body: new Uint8Array(2600),
    });
    avaWs.send({
      t: "op",
      op: { op: "context.share", id: "f1", shared: true, sharedSize: 2500, sharedHash: "a".repeat(64) },
    });
    await avaWs.waitFor((m) => m.t === "op" && m.op.op === "context.share", "f1 context.share");

    stored2Ws.send({
      t: "op",
      op: {
        op: "card.add",
        card: {
          id: "t2",
          kind: "thread",
          x: 0,
          y: 0,
          updatedAt: "2026-12-06T00:00:00Z",
          ownerId: "github:10042",
          parentId: null,
          title: "File test 2",
          goal: "",
          t3: null,
          facts: null,
          closed: null,
        },
      },
    });
    await stored2Ws.waitFor((m) => m.t === "op" && m.op.op === "card.add", "t2 card.add");
    stored2Ws.send({
      t: "op",
      op: {
        op: "context.add",
        item: { id: "f2", kind: "file", name: "b.bin", size: 2000, addedBy: "github:10042", at: "2026-12-06T00:00:00Z", scope: { kind: "thread", cardId: "t2" } },
      },
    });
    await stored2Ws.waitFor((m) => m.t === "op" && m.op.op === "context.add", "f2 context.add");
    // 2600 + 2100 = 4700 > 4096 -> must fail with 413 account_storage_limit_reached
    const put2Over = await fetch(`${BASE}/rooms/${stored2.id}/content/f2`, {
      method: "PUT",
      headers: { Authorization: `Bearer ${stored2.secret}`, "X-Member-Id": "github:10042" },
      body: new Uint8Array(2100),
    });
    const put2OverBody = await put2Over.json();
    // Delete stored2 by owner -> frees stored board slot
    const delRes = await fetch(`${BASE}/rooms/${stored2.id}`, {
      method: "DELETE",
      headers: { Authorization: `Bearer ${avaSession.token}` },
    });
    const storedAfterDelRes = await fetch(`${BASE}/rooms`, {
      method: "POST",
      headers: { "Content-Type": "application/json", Authorization: `Bearer ${avaSession.token}`, ...hostedIp },
      body: JSON.stringify({ name: "Stored replacement", sharingMode: "stored" }),
    });
    check(
      "10h cross-board account storage cap (413) enforced and owner delete frees board slot",
      put1.status === 204 &&
        put2Over.status === 413 &&
        put2OverBody.error === "account_storage_limit_reached" &&
        delRes.status === 204 &&
        storedAfterDelRes.status === 200,
      JSON.stringify({ put1: put1.status, put2: put2Over.status, err: put2OverBody.error, del: delRes.status, repl: storedAfterDelRes.status }),
    );
    stored2Ws.ws.close();

    // 10i. Idle cleanup: warning alarm after 2s, touch resets timer, untouched board expires after 6s + purges R2 + frees ledger
    const waitAfter = async (client, startIdx, pred, what, timeout = 8000) => {
      const deadline = Date.now() + timeout;
      for (;;) {
        for (let i = startIdx; i < client.messages.length; i++) {
          if (pred(client.messages[i])) return { msg: client.messages[i], idx: i + 1 };
        }
        if (Date.now() > deadline) throw new Error(`timed out waiting for ${what}`);
        await new Promise((resolve) => {
          client.waiters.push(resolve);
          setTimeout(resolve, 100);
        });
      }
    };
    let cursor = avaWs.messages.length;
    const w1 = await waitAfter(avaWs, cursor, (m) => m.t === "expiry" && m.expiry.warning === true, "idle warning 1", 6000);
    cursor = w1.idx;
    // Touch resets timer and clears warning
    avaWs.send({ t: "touch" });
    const wReset = await waitAfter(avaWs, cursor, (m) => m.t === "expiry" && m.expiry.warning === false, "idle reset", 4000);
    cursor = wReset.idx;
    // Now leave stored1 untouched so it warns again (~2s) and expires (~6s)
    const w2 = await waitAfter(avaWs, cursor, (m) => m.t === "expiry" && m.expiry.warning === true, "idle warning 2", 6000);
    const expClose = await avaWs.waitClosed(9000);
    const afterExpContent = await fetch(`${BASE}/rooms/${stored1.id}/content/f1`, {
      headers: { Authorization: `Bearer ${stored1.secret}`, "X-Member-Id": "github:10042" },
    });
    const afterExpWs = await fetch(`${BASE}/rooms/${stored1.id}/ws`, {
      headers: { Authorization: `Bearer ${stored1.secret}` },
    });
    const acctAfterExp = await (await fetch(`${BASE}/account`, { headers: { Authorization: `Bearer ${avaSession.token}` } })).json();
    check(
      "10i idle warning alarm, touch reset, full idle expiry (4410/410), R2 purge, and ledger decrement",
      w1.msg.expiry.warning === true &&
        wReset.msg.expiry.warning === false &&
        w2.msg.expiry.warning === true &&
        expClose?.code === 4410 &&
        afterExpContent.status === 410 &&
        afterExpWs.status === 410 &&
        countR2Blobs(hostedPersistDir) === 0 &&
        acctAfterExp.usage.storageBytes === 0 &&
        acctAfterExp.usage.storedBoards === 0,
      JSON.stringify({ expClose, content: afterExpContent.status, ws: afterExpWs.status, r2Blobs: countR2Blobs(hostedPersistDir), usage: acctAfterExp.usage }),
    );
  } finally {
    fakeGh.close();
    rmSync(hostedPersistDir, { recursive: true, force: true });
  }

  // 11. STORED_MODE_ENABLED off (the deployed default): stored is refused, direct works, old stored boards keep working.
  await stopWrangler();
  const flagDir = mkdtempSync(path.join(tmpdir(), "collabcore-flag-"));
  try {
    startWrangler({ persistDir: flagDir }); // the harness turns the flag on by default
    await waitForHealth();
    const onCfg = await (await fetch(`${BASE}/config`)).json();
    const oldStored = await (await fetch(`${BASE}/rooms`, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ name: "Old stored", sharingMode: "stored" }) })).json();
    check("11a flag on: /config says storedModeEnabled true and a stored board is created", onCfg.storedModeEnabled === true && typeof oldStored.id === "string" && oldStored.sharingMode === "stored", JSON.stringify({ onCfg, oldStored }));
    await stopWrangler();
    startWrangler({ persistDir: flagDir, vars: { STORED_MODE_ENABLED: undefined } }); // flag absent: the config file decides
    await waitForHealth();
    const offCfg = await (await fetch(`${BASE}/config`)).json();
    check("11b flag off: /config says storedModeEnabled false", offCfg.storedModeEnabled === false, JSON.stringify(offCfg));
    const post = (body) => fetch(`${BASE}/rooms`, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) });
    const storedRes = await post({ name: "New stored", sharingMode: "stored" });
    const storedBody = await storedRes.json().catch(() => ({}));
    check("11c flag off: creating a stored board is refused with a clear reason", storedRes.status === 403 && storedBody.error === "stored_mode_disabled" && /not enabled/i.test(storedBody.message ?? ""), `${storedRes.status} ${JSON.stringify(storedBody)}`);
    const directRes = await post({ name: "New direct", sharingMode: "direct" });
    const directBody = await directRes.json().catch(() => ({}));
    const noneRes = await post({ name: "New none" });
    const noneBody = await noneRes.json().catch(() => ({}));
    check("11d flag off: direct and not-shared boards are still created", directRes.status === 200 && directBody.sharingMode === "direct" && noneRes.status === 200 && noneBody.sharingMode === "none", `${directRes.status} ${noneRes.status}`);
    const NW = await join(noneBody.id, noneBody.secret, alice);
    openSockets.push(NW);
    NW.send({ t: "op", op: { op: "board.sharing", mode: "stored" } });
    const storedRefused = await NW.waitFor((m) => m.t === "refused" && m.op === "board.sharing", "stored sharing op refused");
    check("11e flag off: the board.sharing op with mode stored is refused with a clear reason", /not enabled/i.test(storedRefused.reason ?? ""), JSON.stringify(storedRefused));
    NW.send({ t: "op", op: { op: "board.sharing", mode: "direct" } });
    await NW.waitFor((m) => m.t === "op" && m.op.op === "board.sharing" && m.op.mode === "direct", "direct sharing op applied");
    check("11f flag off: the board.sharing op with mode direct still applies on a not-shared board", NW.snapshot.board.sharingMode === "none");
    const OW = await join(oldStored.id, oldStored.secret, alice);
    openSockets.push(OW);
    OW.send({ t: "op", op: { op: "card.add", card } });
    await OW.waitFor((m) => m.t === "op" && m.op.op === "card.add", "card.add on the old stored board");
    check("11g flag off: a stored board made while the flag was on still opens and takes ops", OW.snapshot.board.sharingMode === "stored");
  } finally {
    rmSync(flagDir, { recursive: true, force: true });
  }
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
