// End-to-end check of the native client: two real app processes (A signed in to T3 Code, B not) against a real
// `wrangler dev` room and the real T3 Code on :3773. Mirrors e2e/collab.spec.ts (attach, launch, finish).
// Run: node native/e2e/run.mjs   (builds with --features automation first)
import { spawn, execFileSync } from "node:child_process";
import { copyFileSync, createWriteStream, mkdirSync, mkdtempSync, openSync, readFileSync, rmSync } from "node:fs";
import { createServer } from "node:net";
import os from "node:os";
import path from "node:path";
import readline from "node:readline";

const ROOT = path.resolve(import.meta.dirname, "../..");
const NATIVE = path.join(ROOT, "native");
const BIN = path.join(NATIVE, "target/debug/collabcore");
const T3_ORIGIN = "http://127.0.0.1:3773";
const MODEL = "claudeAgent/claude-haiku-5-5";
const TAG = Date.now().toString(36);
const PARENT = `Attach check ${TAG}`;
const PARENT_GOAL = "Show teammates what this thread is for";
const CHILD = `Launch check ${TAG}`;
const CHILD_GOAL = "Reply with the single word OK.";
const SHOTS = process.env.SHOTS_DIR;
const WINID = process.env.WINID_BIN;

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let checks = 0;
function check(cond, what) {
  if (!cond) throw new Error(`FAILED: ${what}`);
  checks++;
  console.log(`  ok  ${what}`);
}

function freePort() {
  return new Promise((resolve) => {
    const s = createServer().listen(0, "127.0.0.1", () => {
      const { port } = s.address();
      s.close(() => resolve(port));
    });
  });
}

async function waitFor(fn, ms, what) {
  const end = Date.now() + ms;
  let last;
  while (Date.now() < end) {
    last = await fn();
    if (last) return last;
    await sleep(250);
  }
  throw new Error(`timed out after ${ms} ms: ${what}`);
}

class App {
  constructor(name, data, env) {
    Object.assign(this, { name, data, env, pending: [] });
  }
  start() {
    this.log = createWriteStream(path.join(this.data, "..", `${this.name}.log`), { flags: "a" });
    this.proc = spawn(BIN, [], {
      env: { ...process.env, ...this.env, COLLABCORE_DATA: this.data, COLLABCORE_AUTOMATION: "1", COLLABCORE_NO_OPEN_URL: "1" },
      stdio: ["pipe", "pipe", "pipe"],
    });
    this.proc.stderr.pipe(this.log);
    readline.createInterface({ input: this.proc.stdout }).on("line", (line) => {
      if (line.startsWith("@@ ")) this.pending.shift()?.(JSON.parse(line.slice(3)));
      else this.log.write(line + "\n");
    });
    this.exited = new Promise((r) => this.proc.on("exit", r));
  }
  cmd(line) {
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error(`${this.name}: no answer to "${line}"`)), 20000);
      this.pending.push((v) => (clearTimeout(timer), resolve(v)));
      this.proc.stdin.write(line + "\n");
    });
  }
  state() {
    return this.cmd("state");
  }
  async click(id) {
    const r = await waitFor(async () => {
      const r = await this.cmd(`click ${id}`);
      return r.ok && r;
    }, 15000, `${this.name} can click ${id}`);
    return r;
  }
  async type(id, text) {
    await this.click(id);
    await this.cmd(`input ${text}`);
  }
  async exists(id) {
    return (await this.cmd(`bounds ${id}`)).ok;
  }
  card(s, title) {
    return s.cards.find((c) => c.title === title);
  }
  async until(pred, ms, what) {
    return waitFor(async () => {
      const s = await this.state();
      return pred(s) && s;
    }, ms, `${this.name}: ${what}`);
  }
  async shot(file) {
    if (!SHOTS || !WINID) return;
    const line = execFileSync(WINID, [String(this.proc.pid)]).toString().split("\n").find((l) => l.includes("CollabCore"));
    const id = line?.split(" ")[0];
    if (id) execFileSync("screencapture", ["-x", "-o", "-l", id, path.join(SHOTS, file)]);
  }
  async stop() {
    this.proc.stdin.end();
    await Promise.race([this.exited, sleep(5000)]);
    if (this.proc.exitCode === null) this.proc.kill();
  }
}

async function mcp(token, name, args) {
  const headers = { "Content-Type": "application/json", Accept: "application/json, text/event-stream", Authorization: `Bearer ${token}` };
  const init = await fetch(`${T3_ORIGIN}/mcp`, {
    method: "POST",
    headers,
    body: JSON.stringify({ jsonrpc: "2.0", id: 0, method: "initialize", params: { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "collabcore-e2e", version: "0" } } }),
  });
  const sid = init.headers.get("mcp-session-id");
  await fetch(`${T3_ORIGIN}/mcp`, { method: "POST", headers: { ...headers, "Mcp-Session-Id": sid }, body: JSON.stringify({ jsonrpc: "2.0", method: "notifications/initialized" }) });
  const res = await fetch(`${T3_ORIGIN}/mcp`, {
    method: "POST",
    headers: { ...headers, "Mcp-Session-Id": sid },
    body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/call", params: { name, arguments: args } }),
  });
  return res.json();
}

const tmp = mkdtempSync(path.join(os.tmpdir(), "collabcore-native-e2e-"));
const dataA = path.join(tmp, "a");
const dataB = path.join(tmp, "b");
let wrangler;
let launchedThreadId = null;
const apps = [];

try {
  console.log("build: cargo build --features automation");
  execFileSync("cargo", ["+1.100.1", "build", "--features", "automation", "--manifest-path", path.join(NATIVE, "Cargo.toml")], { stdio: "inherit" });
  mkdirSync(dataA);
  mkdirSync(dataB);
  copyFileSync(path.join(ROOT, ".data/auth.json"), path.join(dataA, "auth.json"));

  const roomPort = await freePort();
  const deadT3 = await freePort();
  const roomUrl = `http://127.0.0.1:${roomPort}`;
  wrangler = spawn("npx", ["wrangler", "dev", "--config", "service/wrangler.jsonc", "--ip", "127.0.0.1", "--port", String(roomPort), "--persist-to", path.join(tmp, "room"), "--show-interactive-dev-session=false"], {
    cwd: ROOT,
    env: { ...process.env, WRANGLER_SEND_METRICS: "false", CI: "1" },
    stdio: ["ignore", openSync(path.join(tmp, "wrangler.log"), "a"), openSync(path.join(tmp, "wrangler.err.log"), "a")],
    detached: true,
  });
  await waitFor(() => fetch(`${roomUrl}/health`).then((r) => r.ok, () => false), 60000, "room /health");
  console.log(`room: wrangler dev on ${roomPort}, data in ${tmp}`);

  const A = new App("A", dataA, { COLLABCORE_ROOM_URL: roomUrl });
  const B = new App("B", dataB, { COLLABCORE_ROOM_URL: roomUrl, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
  apps.push(A, B);
  A.start();
  B.start();

  console.log("scenario 1: attach");
  await A.until((s) => s.screen === "name", 20000, "first run");
  await A.shot("e2e-first-run.png");
  await A.type("in-name", "Ava");
  await A.click("continue");
  await A.until((s) => s.screen === "pick", 5000, "pick a board");
  await A.type("in-board", `Team board ${TAG}`);
  await A.click("create-board");
  let a = await A.until((s) => s.screen === "board" && s.live, 20000, "board open");
  check(a.board === `Team board ${TAG}`, "A shows the board name");
  a = await A.until((s) => s.t3 === "connected", 20000, "T3 Code connected");
  check(a.t3 === "connected", "A: T3 Code connected");

  const before = execFileSync("pbpaste").toString();
  await A.click("share-link");
  a = await A.state();
  check(a.copied === true, 'A: button reads "Link copied"');
  check(a.clipboard === a.shareLink && new RegExp(`^http://127\\.0\\.0\\.1:${roomPort}/rooms/[A-Za-z0-9_-]+#.+`).test(a.clipboard), "A: clipboard holds the share link");
  const link = a.clipboard;
  if (before) execFileSync("pbcopy", { input: before });

  await B.until((s) => s.screen === "name", 20000, "first run");
  await B.type("in-name", "Ben");
  await B.click("continue");
  await B.until((s) => s.screen === "pick", 5000, "pick a board");
  await B.type("in-link", link);
  await B.click("join-board");
  let b = await B.until((s) => s.screen === "board" && s.live, 20000, "joined board");
  check(b.board === `Team board ${TAG}`, "B shows the same board name");
  check(b.t3 !== "connected", `B: T3 Code not connected (${b.t3})`);
  a = await A.until((s) => s.online.includes("Ben"), 10000, "Ben online");
  b = await B.until((s) => s.online.includes("Ava"), 10000, "Ava online");
  check(a.online.includes("Ben") && b.online.includes("Ava"), "presence: each sees the other online");

  await A.click("new-thread");
  await A.type("in-title", PARENT);
  await A.type("in-goal", PARENT_GOAL);
  await A.click("dlg-add");
  a = await A.until((s) => A.card(s, PARENT) && s.selected === A.card(s, PARENT).id, 10000, "parent card added and selected");
  const parentId = A.card(a, PARENT).id;
  check(A.card(a, PARENT).goal === PARENT_GOAL, "A: card has the goal");
  await A.click("tab-attach");
  await A.until((s) => s.threads > 0, 15000, "thread list loaded");
  await A.shot("e2e-attach-A.png");
  await A.click("thread-0");
  a = await A.until((s) => /^t3code:\/\/threads\//.test(A.card(s, PARENT)?.link ?? "") && A.card(s, PARENT).status !== "Not started", 20000, "attached and has facts");
  check(true, `A: attached, link ${A.card(a, PARENT).link}, status ${A.card(a, PARENT).status}`);

  b = await B.until((s) => {
    const c = B.card(s, PARENT);
    return c && c.owner === "Ava" && c.goal === PARENT_GOAL && /^(Working|Idle|Needs someone|In review|Ready to finish)$/.test(c.status);
  }, 20000, "teammate card with status");
  check(true, `B sees Ava's card, goal and status "${B.card(b, PARENT).status}"`);

  const bounds = (await B.cmd(`bounds card-${parentId}`)).bounds;
  const [x0, y0] = [A.card(a, PARENT).x, A.card(a, PARENT).y];
  const [cx, cy] = [bounds[0] + bounds[2] / 2, bounds[1] + 24];
  await B.cmd(`drag ${cx} ${cy} ${cx + 160} ${cy + 110}`);
  a = await A.until((s) => {
    const c = A.card(s, PARENT);
    return c.x - x0 > 80 && c.y - y0 > 60;
  }, 10000, "drag synced");
  check(true, `B's drag moved the card on A by (${A.card(a, PARENT).x - x0}, ${A.card(a, PARENT).y - y0})`);
  await A.shot("e2e-board-A.png");

  if (await A.exists("panel-close")) await A.click("panel-close");
  await A.until((s) => s.selected === null, 5000, "panel closed");
  let under = (await A.cmd(`bounds card-${parentId}`)).bounds;
  const full = (await A.state()).canvas;
  await A.cmd(`scroll 30 ${full[3] - 30} ${full[2] - 200 - under[0]} 0`);
  under = (await A.cmd(`bounds card-${parentId}`)).bounds;
  await A.click(`card-${parentId}`);
  await A.until((s) => s.selected === parentId, 5000, "parent selected");
  const [kx, ky, kw, kh] = (await A.cmd(`bounds card-${parentId}`)).bounds;
  const [vx, vy, vw, vh] = (await A.state()).canvas;
  check(
    under[0] + under[2] > vx + vw && kx >= vx && kx + kw <= vx + vw && ky >= vy && ky + kh <= vy + vh && Math.abs(kx + kw / 2 - (vx + vw / 2)) < 2,
    `A: selecting a card under the panel (x ${under[0]}..${under[0] + under[2]}) brought it into the ${vw}px canvas (x ${kx}..${kx + kw})`,
  );

  console.log("scenario 2: launch");
  await A.click(`card-${parentId}`);
  await A.until((s) => s.selected === parentId, 5000, "parent selected");
  await A.click("new-thread");
  await A.type("in-title", CHILD);
  await A.type("in-goal", CHILD_GOAL);
  await A.click("dlg-add");
  a = await A.until((s) => A.card(s, CHILD) && s.selected === A.card(s, CHILD).id, 10000, "child card added and selected");
  const childId = A.card(a, CHILD).id;
  check(A.card(a, CHILD).parentId === parentId, "A: child is part of the parent");
  b = await B.until((s) => B.card(s, CHILD), 10000, "child on B");
  check(B.card(b, CHILD).status === "Not started" && B.card(b, CHILD).parentId === parentId, 'B: child is "Not started" under the parent');

  a = await A.until((s) => s.projects.includes("No project") && s.modelKeys.includes(MODEL), 15000, "projects and models loaded");
  await A.click("pick-project");
  await A.click(`project-opt-${a.projects.indexOf("No project")}`);
  await A.click("pick-model");
  await A.click(`model-opt-${a.modelKeys.indexOf(MODEL)}`);
  await A.shot("e2e-launch-form-A.png");
  a = await A.state();
  check(a.chosenProject === "No project" && a.chosenModel === MODEL, `A: launching in "No project" on ${MODEL}`);
  await A.click("launch");
  a = await A.until((s) => A.card(s, CHILD).threadId, 30000, "launched");
  launchedThreadId = A.card(a, CHILD).threadId;
  check(/^t3code:\/\/threads\/[^/]+\/[^/]+$/.test(A.card(a, CHILD).link), `A: launched thread ${launchedThreadId}`);
  b = await B.until((s) => B.card(s, CHILD).status === "Working", 60000, "child Working");
  check(true, 'B: child moved from "Not started" to "Working"');
  b = await B.until((s) => B.card(s, CHILD).status === "Idle", 180000, "child Idle");
  b = await B.until((s) => /\S/.test(B.card(s, CHILD).latest ?? ""), 20000, "latest line");
  check(true, `B: child Idle with latest line "${B.card(b, CHILD).latest}"`);
  await B.shot("e2e-board-B.png");

  await B.click(`card-${childId}`);
  await B.until((s) => s.selected === childId, 5000, "B opened the child");
  check(!(await B.exists("in-edit-title")) && !(await B.exists("mark-done")) && !(await B.exists("open-in-t3")), "B: teammate panel has no edit fields, actions or Open in T3 Code");
  await B.shot("e2e-panel-teammate-B.png");

  await A.click(`card-${childId}`);
  await A.until((s) => s.selected === childId, 5000, "A opened the child");
  await A.shot("e2e-panel-own-A.png");
  await A.click("open-in-t3");
  a = await A.state();
  check(a.lastOpenUrl === A.card(a, CHILD).link, `A: Open in T3 Code hands ${a.lastOpenUrl} to the OS (suppressed in e2e)`);

  console.log("scenario 3: finish");
  await A.click("mark-done");
  b = await B.until((s) => B.card(s, CHILD).status === "Done", 10000, "Done on B");
  check(true, 'B: child is "Done"');
  check(await A.exists("reopen"), "A: Reopen is offered");

  const want = [PARENT, CHILD].sort();
  const titles = (s) => s.cards.map((c) => c.title).sort();
  for (const app of [A, B]) {
    const pid = app.proc.pid;
    await app.stop();
    check(app.proc.exitCode !== null || app.proc.signalCode !== null, `${app.name}: process ${pid} stopped`);
    app.start();
    check(app.proc.pid !== pid, `${app.name}: restarted as process ${app.proc.pid}`);
    const s = await app.until((s) => s.screen === "board" && s.live && s.cards.length === 2, 20000, "board after restart");
    check(s.board === `Team board ${TAG}` && JSON.stringify(titles(s)) === JSON.stringify(want), `${app.name}: same board and cards after restart`);
    check(app.card(s, CHILD).status === "Done" && app.card(s, PARENT).owner === "Ava", `${app.name}: child still "Done", parent still Ava's`);
  }
  b = await B.until((s) => s.online.includes("Ava"), 10000, "Ava online after restart");
  check(true, "B: Ava online after restart");
  console.log(`\nPASS: ${checks} checks`);
} catch (e) {
  console.error(`\n${e.message}\nlogs in ${tmp}`);
  process.exitCode = 1;
} finally {
  for (const app of apps) await app.stop().catch(() => {});
  if (launchedThreadId) {
    const token = JSON.parse(readFileSync(path.join(dataA, "auth.json"), "utf8")).tokens.access_token;
    const r = await mcp(token, "t3_thread_organize", { threadId: launchedThreadId, action: "archive" }).catch((e) => ({ error: e.message }));
    console.log(`archive ${launchedThreadId}: ${r.error ? JSON.stringify(r.error) : r.result?.isError ? "failed" : "ok"}`);
  }
  if (wrangler) process.kill(-wrangler.pid, "SIGTERM");
  if (!process.exitCode && !process.env.KEEP_DATA) rmSync(tmp, { recursive: true, force: true });
}
