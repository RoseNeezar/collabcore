// End-to-end check of the native client: two real app processes against a real `wrangler dev` room and the real
// T3 Code on :3773. A starts from an empty data dir and connects the way a person does (the app makes the pairing link itself with
// the `t3` CLI, then T3 Code's approval page inside the app); B has no T3 Code; C has no `t3` command and pastes a link.
// Run: node native/e2e/run.mjs   (builds with --features automation first)
import { spawn, execFileSync } from "node:child_process";
import { copyFileSync, createWriteStream, existsSync, mkdirSync, mkdtempSync, openSync, readdirSync, readFileSync, realpathSync, renameSync, rmSync, statSync, writeFileSync } from "node:fs";
import { createHash, randomBytes, randomUUID } from "node:crypto";
import dgram from "node:dgram";
import http from "node:http";
import { createConnection, createServer } from "node:net";
import os from "node:os";
import path from "node:path";
import readline from "node:readline";
import { startFakeMcpServer, startFakeT3Server } from "./fake-mcp.mjs";
import { makePng, makeTextPng, makeEmlFixtures, makeLedgerEmails, makePdf, LEDGER_EML, makeAttachmentEmails } from "./fixtures.mjs";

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
const CONNECT_SHOTS = process.env.CONNECT_SHOTS_DIR;
const CONTEXT_SHOTS = process.env.CONTEXT_SHOTS_DIR;
const ADAPTER_SHOTS = process.env.ADAPTER_SHOTS_DIR;
const SHARING_SHOTS = process.env.SHARING_SHOTS_DIR;
const PROD_SHOTS = process.env.PROD_SHOTS_DIR;
const OSS_SHOTS = process.env.OSS_SHOTS_DIR;
const AGENT_MCP_SHOTS = process.env.AGENT_MCP_SHOTS_DIR;
const SLEEP_PAUSE_MS = Number(process.env.SLEEP_PAUSE_MS || 28000);
const OWNER_FIXED_SHOT = process.env.OWNER_FIXED_SHOT;
const LIVE_ROOM_URL = (process.env.LIVE_ROOM_URL || "").trim().replace(/\/+$/, "");
const LIVE_ROOM_TOKEN = (process.env.LIVE_ROOM_TOKEN || "").trim();
const T3_CLI = path.join(os.homedir(), ".t3/bin/t3");
const LINK_EXPIRED = "That link has expired or was already used. Create a new one in T3 Code.";
const NO_AUTO_LINK = "Could not create a link automatically. Paste one from T3 Code.";
const pairingLinks = [];
// SCENARIOS=9,10 runs only those blocks. Scenarios 1 to 8 share their apps and run as one unit when any of them is named.
const SCENARIOS = process.env.SCENARIOS ? new Set(process.env.SCENARIOS.split(",").map((s) => s.trim())) : null;
const runs = (n) => !SCENARIOS || SCENARIOS.has(String(n));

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
    this.proc = spawn(this.bin ?? BIN, [], {
      // No test reads the person's real Chrome: without a stand-in there is no agent app to do it.
      env: { ...process.env, COLLABCORE_AGENT_HOME: path.join(this.data, "agent-home"), COLLABCORE_CLAUDE: "/nonexistent", COLLABCORE_CODEX: "/nonexistent", COLLABCORE_OPEN: "/usr/bin/true", ...this.env, COLLABCORE_DATA: this.data, COLLABCORE_AUTOMATION: "1", COLLABCORE_NO_OPEN_URL: "1", COLLABCORE_NO_CLIPBOARD: "1" },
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
  async reveal(id) {
    const inPaneBody =
      id.startsWith("model-opt-") ||
      id.startsWith("project-opt-") ||
      id.startsWith("thread-") ||
      id === "pick-project" ||
      id === "pick-model" ||
      id === "launch" ||
      id === "tab-attach" ||
      id === "tab-launch";
    if (id.startsWith("lane-card-")) {
      const box = await this.cmd("bounds lanes");
      for (let i = 0; box.ok && i < 20; i++) {
        const r = await this.cmd(`bounds ${id}`);
        const [sx, sy, sw, sh] = (await this.cmd("bounds lanes")).bounds;
        if (!r.ok) return;
        const [x, y, w, h] = r.bounds;
        if (y >= sy && y + h <= sy + sh && x >= sx && x + w <= sx + sw) return;
        await this.cmd(`scroll ${sx + sw / 2} ${sy + sh / 2} ${x < sx ? sx - x + 8 : x + w > sx + sw ? sx + sw - (x + w) - 8 : 0} ${y < sy ? sy - y + 8 : y + h > sy + sh ? sy + sh - (y + h) - 8 : 0}`);
      }
      return;
    }
    const containers = inPaneBody
      ? [
          ...(id.startsWith("model-opt-") ? ["model-options"] : []),
          ...(id.startsWith("project-opt-") ? ["project-options"] : []),
          "pane-body",
        ]
      : id === "ctx-strip-add" ||
          id.startsWith("ctx-chip-") ||
          id.startsWith("ctx-menu-") ||
          id.startsWith("ctx-picker-") ||
          id.startsWith("ctx-pick-") ||
          id.startsWith("ctx-form-") ||
          id.startsWith("source-connect-")
        ? []
        : id.startsWith("map-") || id.startsWith("pull-")
            ? ["context-view"]
            : id.startsWith("screen-frame-") || id.startsWith("region-") || id.startsWith("in-region-")
              ? ["screen-side"]
              : id.startsWith("q-") || id.startsWith("in-q-")
                ? ["questions"]
                : ["pick-screen", "pane-summary", "panel-body"];
    for (const cid of containers) {
      const box = await this.cmd(`bounds ${cid}`);
      if (!box.ok) continue;
      let prevY = null;
      for (let i = 0; i < 20; i++) {
        const r = await this.cmd(`bounds ${id}`);
        if (!r.ok) return;
        const [x, y, , h] = r.bounds;
        const [sx, sy, sw, sh] = (await this.cmd(`bounds ${cid}`)).bounds;
        const pad = Math.min(8, Math.floor(sh / 4));
        if (x < sx || x > sx + sw || (y >= sy + pad && y + h <= sy + sh - pad)) break;
        if (prevY !== null && Math.abs(y - prevY) < 0.5) break;
        prevY = y;
        await this.cmd(`scroll ${sx + sw / 2} ${sy + sh / 2} 0 ${y < sy + pad ? sy + pad - y : sy + sh - pad - (y + h)}`);
      }
    }
  }
  // The nav merge moved some controls behind a menu, a tab or the Sources drawer.
  // When an id is not on screen, open its home first (plan §6: every old id stays reachable).
  openers(id) {
    if (id === "view-context" || id === "view-screens") return ["view-map", "sources-pill"];
    if (id === "view-for-you" || id === "view-questions" || id === "view-decisions") return ["view-inbox"];
    if (id === "view-lanes") return ["view-map"];
    if (id === "new-thread-empty" || id.startsWith("fy-")) return ["view-inbox", "view-for-you"];
    if (id === "board-ctx-add") return ["view-map"];
    if (id.startsWith("ctx-refresh-") || id.startsWith("board-ctx-row-")) return ["view-context"];
    if ((id.startsWith("map-") && id !== "map-tree" && id !== "map-bar") || id.startsWith("pull-")) return ["view-context"];
    if (["switch-boards", "room-settings-btn", "imp-sync", "imp-sync-line", "board-project-change", "board-project-none"].includes(id) || id.startsWith("board-project-opt-"))
      return ["header-more"];
    if (["new-child", "ask-review", "drop", "tab-attach"].includes(id)) return ["card-more"];
    if (id.startsWith("scope-map-") || id.startsWith("scope-pages-") || id.startsWith("scope-item-")) return ["scope-edit"];
    return [];
  }
  async open(id) {
    if (id.startsWith("rail-")) {
      return this.cardTarget(id.slice(5));
    }
    const here = async () => (await this.cmd(`bounds ${id}`)).ok;
    if (await here()) return id;
    for (const o of this.openers(id)) {
      if (await here()) break;
      const t = await this.open(o);
      await this.reveal(t);
      await this.cmd(`click ${t}`);
      // Let the next frame draw before looking for what the click opened.
      await sleep(150);
      await this.cmd("bounds root");
    }
    return id;
  }
  // The old rail row opened a card from any view. Its stand-in is the card on the map; when that card is
  // outside the visible canvas, the same card in "By person" (a scrolling list) opens it instead.
  async cardTarget(cardId) {
    const card = `card-${cardId}`;
    if (!(await this.cmd(`bounds ${card}`)).ok) await this.cmd("click view-map");
    const b = (await this.cmd(`bounds ${card}`)).bounds;
    const cv = (await this.cmd("bounds canvas")).bounds;
    if (b && cv) {
      const [x, y, w, h] = b;
      const [cx, cy, cw, ch] = cv;
      if (x >= cx && y >= cy + 50 && x + w <= cx + cw && y + h <= cy + ch - 110) return card;
    }
    await this.cmd("click view-lanes");
    return `lane-card-${cardId}`;
  }
  async click(id) {
    // The old rail row opened a card without leaving the page; go back to that page after the card opens.
    const before = id.startsWith("rail-") ? (await this.state()).view : null;
    const r = await this.clickOnce(id);
    if (before && before !== "map" && before !== "lanes") {
      const now = (await this.state()).view;
      if (now !== before) await this.clickOnce(`view-${before}`);
    }
    return r;
  }
  async clickOnce(id) {
    const r = await waitFor(async () => {
      const target = await this.open(id);
      await this.reveal(target);
      const r = await this.cmd(`click ${target}`);
      // A map card stands in for the old rail row: done only once the card is open.
      if (r.ok && id.startsWith("rail-") && (await this.state()).selected !== id.slice(5)) return false;
      return r.ok && r;
    }, 15000, `${this.name} can click ${id}`).catch(async (e) => {
      const s = await this.state().catch(() => ({}));
      console.log(`  ${this.name} could not click ${id}: view ${s.view}, selected ${s.selected}, dialog ${s.dialog}, bounds ${JSON.stringify(await this.cmd(`bounds ${id}`))}`);
      if (process.env.FAIL_SHOTS_DIR) await this.snapTo(process.env.FAIL_SHOTS_DIR, `fail-${this.name}-${id}.png`, true).catch(() => {});
      throw e;
    });
    return r;
  }
  async type(id, text) {
    await this.click(id);
    await this.cmd(`input ${text}`);
  }
  async exists(id) {
    if (id.startsWith("rail-")) id = `card-${id.slice(5)}`;
    if (this.openers(id)[0] === "header-more") await this.open(id);
    return (await this.cmd(`bounds ${id}`)).ok;
  }
  card(s, title) {
    return s.cards.find((c) => c.title === title);
  }
  async until(pred, ms, what) {
    let last;
    return waitFor(async () => {
      await this.cmd("bounds root");
      const s = (last = await this.state());
      return pred(s) && s;
    }, ms, `${this.name}: ${what}`).catch((e) => {
      throw new Error(`${e.message} (t3 ${last?.t3}, web view ${JSON.stringify(last?.webview)?.replace(/token=[^&"]+/, "token=(hidden)")})`);
    });
  }
  findWindowId() {
    if (WINID) {
      return execFileSync(WINID, [String(this.proc.pid)]).toString().split("\n").find((l) => l.includes("CollabCore"))?.split(" ")[0];
    }
    const script = `import CoreGraphics; let pid = Int32(CommandLine.arguments[1])!; let list = CGWindowListCopyWindowInfo(.optionOnScreenOnly, kCGNullWindowID) as? [[String: Any]] ?? []; for w in list { if (w[kCGWindowOwnerPID as String] as? Int32) == pid, let b = w[kCGWindowBounds as String] as? [String: Any], (b["Width"] as? Double ?? 0) > 200, let id = w[kCGWindowNumber as String] as? Int { print(id); break } }`;
    return execFileSync("swift", ["-e", script, String(this.proc.pid)], { encoding: "utf8" }).trim();
  }
  capture(dir, file) {
    const id = this.findWindowId();
    if (id) execFileSync("screencapture", ["-x", "-o", "-l", id, path.join(dir, file)]);
  }
  async shot(file) {
    if (SHOTS && WINID) this.capture(SHOTS, file);
  }
  async snapTo(dir, file, allowInlineWinId = false) {
    if (!dir || (!WINID && !allowInlineWinId)) return;
    mkdirSync(dir, { recursive: true });
    try {
      const size = (w, h) => execFileSync("osascript", ["-e", `tell application "System Events" to tell (first process whose unix id is ${this.proc.pid}) to set size of window 1 to {${w}, ${h}}`]);
      size(1440, 901);
      await sleep(300);
      size(1440, 900);
      await sleep(1200);
    } catch {
      await sleep(600);
    }
    this.capture(dir, file);
    console.log(`  shot ${path.join(dir, file)}`);
  }
  async prodSnap(file) {
    await this.snapTo(PROD_SHOTS, file, true);
  }
  async ossSnap(file) {
    await this.snapTo(OSS_SHOTS, file, true);
  }
  async agentMcpSnap(file) {
    await this.snapTo(AGENT_MCP_SHOTS, file, true);
  }
  async snap(file) {
    await this.snapTo(CONNECT_SHOTS, file);
  }
  async ctxSnap(file) {
    await this.snapTo(CONTEXT_SHOTS, file);
  }
  async adapterSnap(file) {
    await this.snapTo(ADAPTER_SHOTS, file);
  }
  async sharingSnap(file) {
    await this.snapTo(SHARING_SHOTS, file);
  }
  // Clicks the first button, radio or label on the web view's page whose text starts with `text`, with a real AppKit
  // mouse event at its centre.
  async webClick(text, enabled = false, viewId = "connect-view") {
    const r = await waitFor(async () => {
      const r = await this.cmd(`web-find ${text}`);
      return r.ok && !(enabled && r.disabled) && r;
    }, 20000, `${this.name}: page shows ${text}`);
    const [vx, vy] = (await this.cmd(`bounds ${viewId}`)).bounds;
    const [x, y, w, h] = r.rect;
    await this.cmd(`web-click ${vx + x + w / 2} ${vy + y + h / 2}`);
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

// The app keeps each data dir's T3 Code sign-in in its own WebKit store, named by a UUID made from the dir's path
// (see ThreadView::new); a test removes the stores it made.
function webStore(dataDir) {
  const b = createHash("sha256").update(realpathSync(dataDir)).digest().subarray(0, 16);
  b[6] = (b[6] & 0x0f) | 0x40;
  b[8] = (b[8] & 0x3f) | 0x80;
  const h = b.toString("hex");
  return path.join(os.homedir(), "Library/WebKit/collabcore/WebsiteDataStore", `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`);
}

// A short-lived, single-use pairing link from the user's running T3 Code (labelled so it is easy to revoke).
function pairingLink() {
  const out = execFileSync(T3_CLI, ["auth", "pairing", "create", "--label", "CollabCore test", "--ttl", "5m", "--base-url", T3_ORIGIN, "--json"]).toString();
  const issued = JSON.parse(out.slice(out.indexOf("{")));
  pairingLinks.push(issued.id);
  console.log(`  made pairing link ${issued.id} (label "CollabCore test")`);
  return issued.pairUrl;
}

function listFilesRecursive(dir) {
  const out = [];
  if (!existsSync(dir)) return out;
  for (const ent of readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, ent.name);
    if (ent.isDirectory()) out.push(...listFilesRecursive(p));
    else if (ent.isFile()) out.push(p);
  }
  return out;
}

function startTcpTap(targetPort) {
  const chunks = [];
  const sockets = new Set();
  const server = createServer((client) => {
    const upstream = createConnection({ host: "127.0.0.1", port: targetPort });
    sockets.add(client);
    sockets.add(upstream);
    client.on("data", (d) => {
      chunks.push(Buffer.from(d));
      if (!upstream.destroyed) upstream.write(d);
    });
    upstream.on("data", (d) => {
      chunks.push(Buffer.from(d));
      if (!client.destroyed) client.write(d);
    });
    const end = () => {
      sockets.delete(client);
      sockets.delete(upstream);
      client.destroy();
      upstream.destroy();
    };
    client.on("error", end);
    upstream.on("error", end);
    client.on("close", end);
    upstream.on("close", end);
  });
  return new Promise((resolve) => {
    server.listen(0, "127.0.0.1", () => {
      const { port } = server.address();
      resolve({
        port,
        url: `http://127.0.0.1:${port}`,
        contains(needle) {
          const all = Buffer.concat(chunks);
          return all.includes(Buffer.from(needle));
        },
        byteCount() {
          return chunks.reduce((n, b) => n + b.length, 0);
        },
        close() {
          for (const s of sockets) s.destroy();
          return new Promise((r) => server.close(() => r()));
        },
      });
    });
  });
}

function parseRoomLink(link) {
  const [before, frag] = link.split("#");
  const roomId = before.split("/rooms/")[1];
  const [secret, ...rest] = frag.split("&");
  const keyPart = rest.find((p) => p.startsWith("k="));
  return { roomId, secret, key: keyPart ? keyPart.slice(2) : null };
}

/** A raw room member that stays connected: `send(op)` sends an op, `replies` collects every server message, `refused(op)` waits for a refusal. */
function rawSession(roomPort, roomId, secret, member) {
  return new Promise((resolve, reject) => {
    const ws = new WebSocket(`ws://127.0.0.1:${roomPort}/rooms/${roomId}/ws`, { headers: { Authorization: `Bearer ${secret}` } });
    const replies = [];
    const timer = setTimeout(() => {
      try { ws.close(); } catch {}
      reject(new Error("raw session timed out"));
    }, 10000);
    ws.addEventListener("open", () => ws.send(JSON.stringify({ t: "hello", member, protocolVersion: 3 })));
    ws.addEventListener("message", (ev) => {
      const m = JSON.parse(String(ev.data));
      replies.push(m);
      if (m.t === "snapshot" && replies.filter((r) => r.t === "snapshot").length === 1) {
        clearTimeout(timer);
        resolve({
          replies,
          send: (op) => ws.send(JSON.stringify({ t: "op", op })),
          refused: (op, ms = 5000) => waitFor(() => replies.find((r) => r.t === "refused" && r.op === op), ms, `room refuses ${op}`),
          close: () => ws.close(),
        });
      }
    });
    ws.addEventListener("error", (e) => {
      clearTimeout(timer);
      reject(e);
    });
  });
}

/** The member secret an app keeps in its data folder; a raw socket that speaks as that app's member must send it. */
const memberSecretOf = (app) => readFileSync(path.join(app.data, "member-secret"), "utf8").trim();

function sendRawWsOp(roomPort, roomId, secret, member, op, memberSecret) {
  return new Promise((resolve, reject) => {
    const ws = new WebSocket(`ws://127.0.0.1:${roomPort}/rooms/${roomId}/ws`, {
      headers: { Authorization: `Bearer ${secret}` },
    });
    const timer = setTimeout(() => {
      try { ws.close(); } catch {}
      reject(new Error("raw ws op timed out"));
    }, 10000);
    ws.addEventListener("open", () => {
      ws.send(JSON.stringify({ t: "hello", member, protocolVersion: 3, ...(memberSecret ? { secret: memberSecret } : {}) }));
    });
    ws.addEventListener("message", (ev) => {
      const m = JSON.parse(String(ev.data));
      if (m.t === "snapshot") {
        ws.send(JSON.stringify({ t: "op", op }));
        setTimeout(() => {
          clearTimeout(timer);
          ws.close();
          resolve(m.board);
        }, 250);
      }
    });
    ws.addEventListener("error", (e) => {
      clearTimeout(timer);
      reject(e);
    });
  });
}

const tmp = mkdtempSync(path.join(os.tmpdir(), "collabcore-native-e2e-"));
const dataA = path.join(tmp, "a");
const dataB = path.join(tmp, "b");
const dataC = path.join(tmp, "c");
const extraDirs = [];
let tcpTap = null;
let wrangler;
let fakeMcp;
let treeMcp;
let treeMcp13;
let figmaMcp15;
let figmaMcp16;
let treeMcp16;
let treeMcp19;
let driveMcp19;
let fakeT319;
let figmaMcp20;
let linearMcp20;
let demoNotion;
let demoFigma;
let launchedThreadId = null;
const extraThreadsToArchive = [];
const apps = [];

try {
  console.log("build: cargo build --features automation");
  execFileSync("cargo", ["+1.100.1", "build", "--features", "automation", "--manifest-path", path.join(NATIVE, "Cargo.toml")], { stdio: "inherit" });
  mkdirSync(dataA);
  mkdirSync(dataB);
  mkdirSync(dataC);

  if (LIVE_ROOM_URL) {
    console.log(`live-smoke: targeting ${LIVE_ROOM_URL}`);
    const deadT3 = await freePort();
    const health = await fetch(`${LIVE_ROOM_URL}/health`);
    check(health.ok, `live room /health returned ${health.status}`);
    const cfgRes = await fetch(`${LIVE_ROOM_URL}/config`);
    const liveCfg = cfgRes.ok ? await cfgRes.json() : { authRequired: false, legacy: true };
    if (liveCfg.authRequired) {
      const anonRes = await fetch(`${LIVE_ROOM_URL}/rooms`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ name: "anon-check" }),
      });
      check(anonRes.status === 401, `live room refuses anonymous POST /rooms (${anonRes.status})`);
      if (!LIVE_ROOM_TOKEN) {
        console.log("live-smoke: hosted room requires sign-in; anonymous create refused (401). Set LIVE_ROOM_TOKEN to run authenticated board smoke.");
        console.log(`\nPASS: ${checks} live-smoke checks`);
        process.exit(0);
      }
    }

    const rand = randomBytes(4).toString("hex");
    const storedBoardName = `zz live smoke stored ${rand}`;
    const directBoardName = `zz live smoke direct ${rand}`;

    // ---- live smoke 1: Stored, encrypted ----
    console.log(`live-smoke 1: Stored, encrypted ("${storedBoardName}")`);
    const dataSA = path.join(tmp, "live-sa");
    const dataSB = path.join(tmp, "live-sb");
    mkdirSync(dataSA);
    mkdirSync(dataSB);
    extraDirs.push(dataSA, dataSB);
    if (LIVE_ROOM_TOKEN) {
      const acctRes = await fetch(`${LIVE_ROOM_URL}/account`, { headers: { Authorization: `Bearer ${LIVE_ROOM_TOKEN}` } });
      check(acctRes.ok, `live room /account returned ${acctRes.status}`);
      const acct = (await acctRes.json()).account;
      writeFileSync(
        path.join(dataSA, "account.json"),
        JSON.stringify({ sessions: { [LIVE_ROOM_URL]: { token: LIVE_ROOM_TOKEN, expiresAt: 0, account: acct } } }),
      );
      writeFileSync(path.join(dataSA, "identity.json"), JSON.stringify({ id: acct.id, name: acct.name, color: "#4FD3A6" }));
    }

    let SA = new App("LiveSA", dataSA, { COLLABCORE_ROOM_URL: LIVE_ROOM_URL, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
    const SB = new App("LiveSB", dataSB, { COLLABCORE_ROOM_URL: LIVE_ROOM_URL, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
    apps.push(SA, SB);
    SA.start();
    SB.start();

    if (!LIVE_ROOM_TOKEN) {
      await SA.until((s) => s.screen === "name", 20000, "LiveSA first run");
      await SA.type("in-name", "Ava");
      await SA.click("continue");
    }
    await SA.until((s) => s.screen === "pick", 10000, "LiveSA pick board");
    await SA.type("in-board", storedBoardName);
    await SA.click("sharing-opt-stored");
    await SA.until((s) => s.createSharingMode === "stored", 5000, "LiveSA selected stored sharing");
    await SA.click("create-board");
    let sa = await SA.until((s) => s.screen === "board" && s.live, 25000, "LiveSA stored board open");
    check(sa.sharingMode === "stored" && sa.hasSharingKey, `LiveSA: created Stored board "${storedBoardName}" over HTTPS/WSS`);

    await SB.until((s) => s.screen === "name", 20000, "LiveSB first run");
    if (await SB.exists("skip-to-join")) {
      await SB.click("skip-to-join");
    }
    await SB.type("in-name", "Ben");
    await SB.click("continue");
    await SB.until((s) => s.screen === "pick", 5000, "LiveSB pick board");
    await SB.type("in-link", sa.shareLink);
    await SB.click("join-board");
    let sb = await SB.until((s) => s.screen === "board" && s.live && s.online.includes("Ava"), 25000, "LiveSB joined stored board");
    check(sb.sharingMode === "stored" && sb.hasSharingKey, "LiveSB: joined Stored board by invite link");

    await SA.click("view-map");
    await SA.until((s) => s.view === "map", 5000, "LiveSA on map");
    await SA.click("new-thread");
    await SA.type("in-title", "Live smoke card");
    await SA.type("in-goal", "Verify card sync and encrypted file sharing");
    await SA.click("dlg-add");
    sa = await SA.until((s) => s.cards.some((c) => c.title === "Live smoke card"), 15000, "LiveSA card created");
    const storedCard = sa.cards.find((c) => c.title === "Live smoke card");
    sb = await SB.until((s) => s.cards.some((c) => c.id === storedCard.id), 15000, "LiveSB received card");
    check(sb.cards.some((c) => c.id === storedCard.id && c.title === "Live smoke card"), "LiveSB: card synced A -> B over WSS");

    const storedPath = path.join(tmp, "live-stored-smoke.pdf");
    const storedBytes = Buffer.from(`%PDF-1.4\n% LIVE_STORED_${rand}\n` + "S".repeat(24 * 1024) + "\n%%EOF\n");
    writeFileSync(storedPath, storedBytes);
    const storedFileRes = await SA.cmd(`add-file ${storedPath}`);
    check(storedFileRes.ok, "LiveSA: attached file");
    sa = await SA.until((s) => s.contexts.some((c) => c.id === storedFileRes.id), 15000, "LiveSA file synced");
    await SA.click(`ctx-share-${storedFileRes.id}`);
    sa = await SA.until((s) => s.contexts.find((c) => c.id === storedFileRes.id)?.shared, 20000, "LiveSA shared file");
    check(true, "LiveSA: encrypted and uploaded file to live room");

    // A quits before B fetches
    const { roomId: storedRoomId, secret: storedSecret } = parseRoomLink(sa.shareLink);
    await SA.stop();
    sb = await SB.until(
      (s) => !s.online.includes("Ava") && s.contexts.find((c) => c.id === storedFileRes.id)?.shared,
      20000,
      "LiveSB sees Ava offline and item shared",
    );
    await SB.click(`rail-${storedCard.id}`);
    await SB.until((s) => s.selected === storedCard.id, 5000, "LiveSB opened card");
    sb = await SB.until(
      (s) => s.contexts.find((c) => c.id === storedFileRes.id)?.fetchState === "ready",
      25000,
      "LiveSB fetched stored file while Ava offline",
    );
    const sbStoredFile = sb.contexts.find((c) => c.id === storedFileRes.id);
    check(
      sbStoredFile.localPath &&
        existsSync(sbStoredFile.localPath) &&
        (statSync(sbStoredFile.localPath).mode & 0o777) === 0o600 &&
        Buffer.compare(storedBytes, readFileSync(sbStoredFile.localPath)) === 0,
      "LiveSB: downloaded and decrypted file while A was offline (bytes match, mode 0o600)",
    );

    // Restart A on saved data dir, unshare, verify object deleted (404)
    SA = new App("LiveSA2", dataSA, { COLLABCORE_ROOM_URL: LIVE_ROOM_URL, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
    apps.push(SA);
    SA.start();
    await SA.until((s) => s.screen === "board" && s.live, 25000, "LiveSA2 reopened saved live board");
    await SA.click(`rail-${storedCard.id}`);
    await SA.click(`ctx-unshare-${storedFileRes.id}`);
    await SB.until((s) => !s.contexts.find((c) => c.id === storedFileRes.id)?.shared, 15000, "LiveSB sees unshare");
    const delCheck = await fetch(`${LIVE_ROOM_URL}/rooms/${storedRoomId}/content/${storedFileRes.id}`, {
      method: "GET",
      headers: { Authorization: `Bearer ${storedSecret}`, "X-Member-Id": sb.me.id },
    });
    check(delCheck.status === 404, `LiveSA2: unshare deleted stored object on live room (HTTP ${delCheck.status})`);
    await SA.stop();
    await SB.stop();

    // ---- live smoke 2: Direct between teammates ----
    console.log(`live-smoke 2: Direct between teammates ("${directBoardName}")`);
    const dataDA = path.join(tmp, "live-da");
    const dataDB = path.join(tmp, "live-db");
    mkdirSync(dataDA);
    mkdirSync(dataDB);
    extraDirs.push(dataDA, dataDB);

    const DA = new App("LiveDA", dataDA, { COLLABCORE_ROOM_URL: LIVE_ROOM_URL, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
    const DB = new App("LiveDB", dataDB, { COLLABCORE_ROOM_URL: LIVE_ROOM_URL, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
    apps.push(DA, DB);
    DA.start();
    DB.start();

    await DA.until((s) => s.screen === "name", 20000, "LiveDA first run");
    await DA.type("in-name", "Ava");
    await DA.click("continue");
    await DA.until((s) => s.screen === "pick", 5000, "LiveDA pick board");
    await DA.type("in-board", directBoardName);
    await DA.click("sharing-opt-direct");
    await DA.until((s) => s.createSharingMode === "direct", 5000, "LiveDA selected direct sharing");
    await DA.click("create-board");
    let da = await DA.until((s) => s.screen === "board" && s.live, 25000, "LiveDA direct board open");
    check(da.sharingMode === "direct" && !da.hasSharingKey, `LiveDA: created Direct board "${directBoardName}"`);

    await DB.until((s) => s.screen === "name", 20000, "LiveDB first run");
    await DB.type("in-name", "Ben");
    await DB.click("continue");
    await DB.until((s) => s.screen === "pick", 5000, "LiveDB pick board");
    await DB.type("in-link", da.shareLink);
    await DB.click("join-board");
    let db = await DB.until((s) => s.screen === "board" && s.live && s.online.includes("Ava"), 25000, "LiveDB joined direct board");
    await DA.until((s) => s.online.includes("Ben"), 20000, "LiveDA sees Ben online");

    await DA.click("view-map");
    await DA.until((s) => s.view === "map", 5000, "LiveDA on map");
    await DA.click("new-thread");
    await DA.type("in-title", "Live direct card");
    await DA.type("in-goal", "Verify direct transfer via live signalling room");
    await DA.click("dlg-add");
    da = await DA.until((s) => s.cards.some((c) => c.title === "Live direct card"), 15000, "LiveDA card created");
    const directCard = da.cards.find((c) => c.title === "Live direct card");

    const directPath = path.join(tmp, "live-direct-smoke.pdf");
    const directBytes = Buffer.from(`%PDF-1.4\n% LIVE_DIRECT_${rand}\n` + "D".repeat(24 * 1024) + "\n%%EOF\n");
    writeFileSync(directPath, directBytes);
    const directFileRes = await DA.cmd(`add-file ${directPath}`);
    check(directFileRes.ok, "LiveDA: attached file for direct sharing");
    await DA.until((s) => s.contexts.some((c) => c.id === directFileRes.id), 15000, "LiveDA file synced");
    await DB.until((s) => s.contexts.find((c) => c.id === directFileRes.id)?.shared, 15000, "LiveDB sees direct shared file");

    await DB.click(`rail-${directCard.id}`);
    await DB.until((s) => s.selected === directCard.id, 5000, "LiveDB opened card");
    db = await DB.until(
      (s) => {
        const c = s.contexts.find((x) => x.id === directFileRes.id);
        return c && (c.fetchState === "ready" || c.fetchError);
      },
      25000,
      "LiveDB direct transfer finished",
    );
    const dbDirectCtx = db.contexts.find((c) => c.id === directFileRes.id);
    const diag = db.lastDirectTransfer;
    console.log(
      `  direct-diag: connected=${diag?.connected ?? false}, connectedVia=${diag?.connectedVia ?? "none"}, useStun=${diag?.useStun}, stunSucceeded=${diag?.stunSucceeded}, local=${JSON.stringify(diag?.localCandidates ?? [])}, remote=${JSON.stringify(diag?.remoteCandidates ?? [])}`,
    );
    check(
      dbDirectCtx.fetchState === "ready" &&
        dbDirectCtx.localPath &&
        existsSync(dbDirectCtx.localPath) &&
        (statSync(dbDirectCtx.localPath).mode & 0o777) === 0o600 &&
        Buffer.compare(directBytes, readFileSync(dbDirectCtx.localPath)) === 0,
      `LiveDB: direct transfer succeeded via ${diag?.connectedVia ?? "unknown"} (bytes match, mode 0o600${dbDirectCtx.fetchError ? `, err=${dbDirectCtx.fetchError}` : ""})`,
    );
    await DA.stop();
    await DB.stop();

    console.log(`live-smoke boards left on live room: "${storedBoardName}", "${directBoardName}"`);
    console.log(`\nPASS: ${checks} live-smoke checks`);
  } else {

  fakeMcp = await startFakeMcpServer();
  console.log(`fake-mcp: listening on ${fakeMcp.url}`);

  const roomPort = await freePort();
  const deadT3 = await freePort();
  const roomUrl = `http://127.0.0.1:${roomPort}`;
  wrangler = spawn("npx", ["wrangler", "dev", "--config", "service/wrangler.selfhost.jsonc", "--ip", "127.0.0.1", "--port", String(roomPort), "--persist-to", path.join(tmp, "room"), "--var", "STORED_MODE_ENABLED:true", "--show-interactive-dev-session=false"], {
    cwd: ROOT,
    env: { ...process.env, WRANGLER_SEND_METRICS: "false", CI: "1" },
    stdio: ["ignore", openSync(path.join(tmp, "wrangler.log"), "a"), openSync(path.join(tmp, "wrangler.err.log"), "a")],
    detached: true,
  });
  await waitFor(() => fetch(`${roomUrl}/health`).then((r) => r.ok, () => false), 60000, "room /health");
  console.log(`room: wrangler dev on ${roomPort}, data in ${tmp}`);

  // Scenarios 1 to 8 (not re-indented): they share apps A and B.
  if ([1, 2, 3, 4, 5, 6, 7, 8].some(runs)) {
  const A = new App("A", dataA, { COLLABCORE_ROOM_URL: roomUrl, COLLABCORE_MCP_NOTION_URL: fakeMcp.url });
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
  await A.click("sharing-opt-none");
  await A.click("create-board");
  let a = await A.until((s) => s.screen === "board" && s.live, 20000, "board open");
  check(a.board === `Team board ${TAG}`, "A shows the board name");
  a = await A.until((s) => s.t3 === "needs-auth", 20000, "T3 Code not connected yet");
  check(await A.exists("t3-connect"), "A: a fresh data dir is not connected, and the rail offers Connect");
  // Nothing is pasted: the app makes the pairing link itself with T3 Code's `t3` command (label "CollabCore").
  await A.click("t3-connect");
  // `bounds` draws a frame first: a test window that other apps cover does not draw on its own.
  a = await A.until((s) => s.t3 === "awaiting-approval" && s.webview?.shown && s.webview.current?.startsWith(`${T3_ORIGIN}/connect-agent`), 30000, "approval page in the app");
  check((await A.exists("connect-title")) && (await A.exists("connect-view")), "A: T3 Code's approval page (/connect-agent) opens inside CollabCore, no browser");
  await A.webClick("Supervised");
  await waitFor(async () => (await A.cmd("web-find Supervised")).checked, 10000, "Supervised chosen on T3 Code's page");
  check(true, "A: a real click on T3 Code's page chooses Supervised");
  await A.snap("2-approval-page.png");
  await A.webClick("Approve", true);
  a = await A.until((s) => s.t3 === "connected" || s.t3.startsWith("failed"), 30000, "connected after approving");
  check(a.t3 === "connected" && !(await A.exists("connect")), `A: approving Supervised connects T3 Code (${a.t3}) and closes the connect screen`);
  check(a.view === "map" && (await A.exists("paste-url")) && (await A.exists("new-thread")), "A: opens on the Map with the paste bar and New thread");
  await A.click("view-for-you");
  a = await A.until((s) => s.view === "for-you", 5000, "A on For you");
  check(
    a.headline === "Nothing needs you right now" && (await A.exists("headline")) && (await A.exists("new-thread-empty")),
    `A: Inbox opens on Needs you ("${a.headline}") with a New thread button on the empty board`,
  );
  check(
    (await A.exists("view-map")) && (await A.exists("view-inbox")) && (await A.exists("view-for-you")) && a.people.length === 1 && a.people[0].name === "Ava" && a.people[0].presence === "you",
    "A: the sidebar has Map and Inbox (on Needs you) and lists Ava as you",
  );

  await A.click("share-link");
  a = await A.state();
  check(a.copied === true, 'A: button reads "Link copied"');
  check(a.clipboard === a.shareLink && new RegExp(`^http://127\\.0\\.0\\.1:${roomPort}/rooms/[A-Za-z0-9_-]+#.+`).test(a.clipboard), "A: clipboard holds the share link");
  const link = a.clipboard;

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
  check(
    a.hereNow === "2 of 2 here now" && (await A.exists("here-now")) && a.people.find((p) => p.name === "Ben")?.presence === "here now",
    `A: header reads "${a.hereNow}" and the rail shows Ben here now`,
  );

  await A.click("view-map");
  a = await A.until((s) => s.view === "map", 5000, "map view");
  check(await A.exists("new-thread"), "A: Map view has New thread");
  await A.click("new-thread");
  await A.type("in-title", PARENT);
  await A.type("in-goal", PARENT_GOAL);
  await A.click("dlg-add");
  a = await A.until((s) => A.card(s, PARENT) && s.selected === A.card(s, PARENT).id, 10000, "parent card added and selected");
  const parentId = A.card(a, PARENT).id;
  check(A.card(a, PARENT).goal === PARENT_GOAL, "A: card has the goal");
  check((await A.exists(`rail-${parentId}`)) && a.people[0].threads.some((t) => t.title === PARENT && t.status === "Not started"), "A: rail lists the new thread under Ava as Not started");
  await A.click("tab-attach");
  await A.until((s) => s.threads > 0, 15000, "thread list loaded");
  await A.shot("e2e-attach-A.png");
  await A.click("thread-0");
  a = await A.until((s) => /^t3code:\/\/threads\//.test(A.card(s, PARENT)?.link ?? "") && A.card(s, PARENT).status !== "Not started", 20000, "attached and has facts");
  check(true, `A: attached, link ${A.card(a, PARENT).link}, status ${A.card(a, PARENT).status}`);
  await A.snap("3-connected-board.png");

  b = await B.until((s) => {
    const c = B.card(s, PARENT);
    return c && c.owner === "Ava" && c.goal === PARENT_GOAL && /^(Working|Idle|Needs someone|In review|Landing)$/.test(c.status);
  }, 20000, "teammate card with status");
  check(true, `B sees Ava's card, goal and status "${B.card(b, PARENT).status}"`);
  const parentStatus = B.card(b, PARENT).status;
  await B.click("view-for-you");
  b = await B.until((s) => s.view === "for-you", 5000, "B on For you");
  const parentRow = b.forYou.find((g) => g.group === parentStatus)?.rows.find((r) => r.title === PARENT);
  check(b.view === "for-you" && parentRow?.reason.includes("Ava") && parentRow?.action === "View" && (await B.exists(`fy-${parentId}`)), `B: For you lists Ava's thread under "${parentStatus}" with a View button`);
  await B.click("view-lanes");
  await B.until((s) => s.view === "lanes", 5000, "lanes view");
  check(
    (await B.exists(`lane-${a.me.id}`)) && (await B.exists(`lane-${b.me.id}`)) && (await B.exists(`lane-card-${parentId}`)),
    "B: Lanes has a lane for Ava and for Ben, with Ava's card in Ava's lane",
  );
  await B.click("view-map");
  await B.until((s) => s.view === "map", 5000, "map view on B");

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
  await A.cmd(`scroll ${full[0] + 30} ${full[1] + full[3] - 30} ${full[0] + full[2] - 200 - under[0]} 0`);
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

  console.log("scenario 2a: connect Notion MCP, pick item, add link & file, launch with fetched text");
  const NOTION_URL = "https://www.notion.so/Checkout-spec-0123456789abcdef0123456789abcdef";
  const NOTION_PASTE_URL = "https://www.notion.so/Auth-rollout-fedcba9876543210fedcba9876543210";
  const FIGMA_URL = "https://www.figma.com/file/abc123/Mobile-flow";
  const sampleFile = path.join(tmp, "payments-api.pdf");
  writeFileSync(sampleFile, "%PDF-1.4\n% CollabCore context e2e test file\n" + "x".repeat(4096));

  // Connect Notion through the app's own WKWebView OAuth flow against fake-mcp
  await A.click("board-ctx-add");
  await A.until((s) => s.contextMenu, 5000, "A: context menu opened");
  await A.click("ctx-menu-notion");
  await A.until(
    (s) => s.sourceConnect?.source === "notion" && s.sourceConnect?.stage === "signing-in" && s.webview?.shown && s.webview.current?.startsWith(`${fakeMcp.origin}/authorize`),
    20000,
    "A: Notion OAuth sign-in page loaded in WKWebView",
  );
  await A.webClick("Approve access", false, "source-connect-view");
  a = await A.until(
    (s) => s.connectedSources?.includes("notion") && s.contextPicker?.source === "notion" && !s.contextPicker.loading && s.contextPicker.hits.length >= 2,
    20000,
    "A: Notion connected and picker populated",
  );
  const authPath = path.join(dataA, "context-auth.json");
  const authMode = statSync(authPath).mode & 0o777;
  check(
    authMode === 0o600 && fakeMcp.control.stats.registrations >= 1 && fakeMcp.control.stats.tokenExchanges >= 1,
    `A: connected Notion via OAuth+PKCE+DCR and stored private token (mode 0o${authMode.toString(8)})`,
  );
  await A.adapterSnap("2-picker.png");

  // Pick Checkout spec for whole board from the picker (no URL pasting!)
  await A.click("ctx-pick-0");
  a = await A.until((s) => s.contexts.some((c) => c.kind === "link" && c.title === "Checkout spec" && c.scope === "board"), 15000, "picked Notion page added");
  const notionCtx = a.contexts.find((c) => c.title === "Checkout spec");
  const localCacheFile = path.join(dataA, "context-cache", `${notionCtx.id}.md`);
  check(
    notionCtx.source === "Notion" &&
      notionCtx.url === NOTION_URL &&
      notionCtx.via === "mcp" &&
      notionCtx.docKind === "page" &&
      typeof notionCtx.fetchedAt === "string" &&
      notionCtx.hasLocalText === true &&
      existsSync(localCacheFile) &&
      (statSync(localCacheFile).mode & 0o777) === 0o600 &&
      readFileSync(localCacheFile, "utf8").includes("UNIQUE_MCP_BODY_V1") &&
      (await A.exists(`pane-ctx-row-${notionCtx.id}`)),
    "A: picked Notion item via adapter with fetched title, metadata, and private 0o600 cached text",
  );

  // Thread-scoped link (Figma — opens clean link form with no dead-end signup/client-ID prompt)
  await A.click("ctx-add-btn");
  await A.click("ctx-menu-figma");
  a = await A.until((s) => s.contextForm?.source === "figma", 5000, "A: Figma link form opened");
  check(
    !a.contextForm?.fallbackReason && !(await A.exists("ctx-fallback-reason")),
    "A: Figma opens clean link form with no dead-end sign-in or client-ID prompt",
  );
  await A.type("in-context-url", FIGMA_URL);
  await A.type("in-context-title", "Figma mobile flow");
  await A.click("ctx-form-submit");
  a = await A.until((s) => s.contexts.some((c) => c.kind === "link" && c.title === "Figma mobile flow" && c.scope === "thread" && c.cardId === childId), 10000, "thread Figma link added");
  const figmaCtx = a.contexts.find((c) => c.title === "Figma mobile flow");
  check(figmaCtx.source === "Figma" && figmaCtx.via === "link" && (await A.exists(`pane-ctx-row-${figmaCtx.id}`)), "A: added thread-scoped Figma link and sees it in own pane");

  // Thread-scoped local file via automation hook
  const fileRes = await A.cmd(`add-file ${sampleFile}`);
  check(fileRes.ok && typeof fileRes.id === "string", "A: added file context via automation hook");
  a = await A.until((s) => s.contexts.some((c) => c.id === fileRes.id && c.kind === "file"), 10000, "file context synced");
  const fileCtx = a.contexts.find((c) => c.id === fileRes.id);
  check(
    fileCtx.name === "payments-api.pdf" &&
      fileCtx.scope === "thread" &&
      fileCtx.cardId === childId &&
      typeof fileCtx.localPath === "string" &&
      fileCtx.localPath.includes("context-files") &&
      (await A.exists(`pane-ctx-row-${fileCtx.id}`)),
    `A: file context stored locally at ${fileCtx.localPath} and shown in own pane`,
  );

  // Verify layout bug fix 1: + Add context button is NOT clipped with 3 items in own pane
  {
    const sumB = (await A.cmd("bounds pane-summary")).bounds;
    const addB = (await A.cmd("bounds ctx-add-btn")).bounds;
    check(
      sumB && addB && addB[1] >= sumB[1] && addB[1] + addB[3] <= sumB[1] + sumB[3],
      "A: + Add context button is visible and unclipped inside own-pane summary with 3 items",
    );
  }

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
  check(
    a.lastLaunchMessage?.includes(NOTION_URL) &&
      a.lastLaunchMessage?.includes("Checkout spec") &&
      a.lastLaunchMessage?.includes("UNIQUE_MCP_BODY_V1") &&
      a.lastLaunchMessage?.includes(FIGMA_URL) &&
      a.lastLaunchMessage?.includes("Figma mobile flow") &&
      a.lastLaunchMessage?.includes(fileCtx.localPath),
    "A: launch message included fetched Notion text, both links, and the local file path",
  );
  {
    const token = JSON.parse(readFileSync(path.join(dataA, "auth.json"), "utf8")).tokens.access_token;
    const readRes = await mcp(token, "t3_thread_read", { threadId: launchedThreadId, maxCharsPerItem: 20000 });
    const rawRead = JSON.stringify(readRes);
    check(
      rawRead.includes(NOTION_URL) && rawRead.includes("UNIQUE_MCP_BODY_V1") && rawRead.includes(FIGMA_URL) && rawRead.includes(fileCtx.localPath),
      "T3 Code: launched thread's stored message received fetched Notion text, links, and local file path",
    );
  }
  b = await B.until((s) => B.card(s, CHILD).status === "Working", 60000, "child Working");
  check(true, 'B: child moved from "Not started" to "Working"');
  b = await B.until((s) => B.card(s, CHILD).status === "Idle", 180000, "child Idle");
  b = await B.until((s) => /\S/.test(B.card(s, CHILD).latest ?? ""), 20000, "latest line");
  check(true, `B: child Idle with latest line "${B.card(b, CHILD).latest}"`);
  await B.shot("e2e-board-B.png");

  await B.click("view-for-you");
  b = await B.until((s) => s.view === "for-you" && s.forYou.find((g) => g.group === "Idle")?.rows.some((r) => r.title === CHILD), 5000, "child in For you");
  check((await B.exists(`fy-${childId}`)) && b.forYou.find((g) => g.group === "Idle").rows.find((r) => r.title === CHILD).reason === "Ava", 'B: For you lists the child under "Idle" as Ava\'s');
  await B.click(`fy-act-${childId}`);
  await B.until((s) => s.selected === childId, 5000, "B opened the child");
  check(
    (await B.exists("pane-notice")) && !(await B.exists("in-edit-title")) && !(await B.exists("mark-done")) && !(await B.exists("open-in-t3")) && !(await B.exists("thread-view")),
    "B: View opens the teammate pane: summary notice, no edit fields, actions, Open in T3 Code or chat",
  );
  b = await B.state();
  const bFileCtx = b.contexts.find((c) => c.id === fileCtx.id);
  const bNotionCtx = b.contexts.find((c) => c.id === notionCtx.id);
  check(
    (await B.exists("team-context")) &&
      (await B.exists(`pane-ctx-row-${notionCtx.id}`)) &&
      (await B.exists(`pane-ctx-row-${figmaCtx.id}`)) &&
      (await B.exists(`pane-ctx-row-${fileCtx.id}`)) &&
      !(await B.exists("ctx-add-btn")) &&
      !(await B.exists(`ctx-del-${notionCtx.id}`)) &&
      !(await B.exists(`ctx-refresh-${notionCtx.id}`)) &&
      bNotionCtx &&
      bNotionCtx.title === "Checkout spec" &&
      bNotionCtx.docKind === "page" &&
      bNotionCtx.via === "mcp" &&
      typeof bNotionCtx.fetchedAt === "string" &&
      bNotionCtx.hasLocalText === false &&
      !existsSync(path.join(dataB, "context-cache", `${notionCtx.id}.md`)) &&
      bFileCtx &&
      !bFileCtx.localPath,
    "B: teammate pane shows MCP metadata read-only with NO private fetched text or local file path leaked",
  );
  await B.shot("e2e-panel-teammate-B.png");
  await B.ctxSnap("5-teammate-pane.png");
  await B.adapterSnap("4-teammate-pane.png");

  await A.click(`card-${childId}`);
  await A.until((s) => s.selected === childId, 5000, "A opened the child");
  check((await A.exists("team-sees")) && (await A.exists("mark-done")) && (await A.exists("thread-view")) && !(await A.exists("pane-notice")), "A: own pane shows what the team sees, Mark done and the T3 Code view");
  const childPage = A.card(a, CHILD).link.replace(/^t3code:\/\/threads\//, `${T3_ORIGIN}/`);
  a = await A.until((s) => s.webview?.shown && s.webview.current?.startsWith(childPage), 20000, "child's chat in the pane");
  check(!(await A.exists("pane-connect")), `A: the pane shows the thread's chat at ${a.webview.current} with no second sign-in`);

  // Verify context strip directly above the embedded chat, all 3 chips, AND layout bug fix 2 (single row, no wrap)
  const stripB = (await A.cmd("bounds context-strip")).bounds;
  const viewB = (await A.cmd("bounds thread-view")).bounds;
  const chip0B = (await A.cmd(`bounds ctx-chip-${notionCtx.id}`)).bounds;
  const stripAddB = (await A.cmd("bounds ctx-strip-add")).bounds;
  check(
    stripB &&
      viewB &&
      chip0B &&
      stripAddB &&
      stripB[1] + stripB[3] <= viewB[1] + 2 &&
      Math.abs(stripAddB[1] - chip0B[1]) <= 4 &&
      stripB[3] <= 42 &&
      (await A.exists(`ctx-chip-${notionCtx.id}`)) &&
      (await A.exists(`ctx-chip-${figmaCtx.id}`)) &&
      (await A.exists(`ctx-chip-${fileCtx.id}`)) &&
      (await A.exists("ctx-strip-add")),
    "A: context strip sits directly above chat on a single row with all 3 chips and + Add context un-wrapped",
  );
  check(
    a.today.includes("Ava added Checkout spec to the board") &&
      a.today.includes(`Ava added Figma mobile flow to ${CHILD}`) &&
      a.today.includes(`Ava added payments-api.pdf to ${CHILD}`),
    "A: board history recorded adding shared item, thread link, and file",
  );

  // Capture own pane with fetched item, Refresh button, unclipped + Add context, and single-row strip
  await A.reveal("own-context");
  await A.ctxSnap("1-own-pane.png");
  await A.adapterSnap("3-own-pane-fetched.png");
  await A.reveal("team-sees");
  await A.ctxSnap("4-strip-above-chat.png");

  // Open menu from the strip's "+ Add context" chip -> screenshot menu showing connect state
  await A.click("ctx-strip-add");
  await A.until((s) => s.contextMenu && (s.selected === childId), 5000, "menu opened from strip");
  check(await A.exists("ctx-menu"), "A: + Add context chip opens the Add context menu");
  await A.ctxSnap("2-add-menu.png");
  await A.adapterSnap("1-menu-connect-state.png");

  // Refresh the MCP-backed Notion item -> updates title, fetchedAt, local cached text, and syncs metadata to B
  await A.click("ctx-strip-add");
  await A.until((s) => !s.contextMenu, 5000, "menu closed");
  fakeMcp.control.bumpVersion();
  await A.click(`ctx-refresh-${notionCtx.id}`);
  a = await A.until((s) => s.contexts.find((c) => c.id === notionCtx.id)?.title === "Checkout spec (v2)", 15000, "A: refreshed Notion item");
  b = await B.until((s) => B.state && s.contexts.find((c) => c.id === notionCtx.id)?.title === "Checkout spec (v2)", 15000, "B: received refreshed metadata");
  check(
    readFileSync(localCacheFile, "utf8").includes("UNIQUE_MCP_BODY_V2") &&
      !existsSync(path.join(dataB, "context-cache", `${notionCtx.id}.md`)),
    "A & B: Refresh updated local cached text on A and synced refreshed title metadata to B",
  );

  // Actually exercise "Send to agent" on the real launched thread we created
  await A.click(`ctx-send-${notionCtx.id}`);
  a = await A.until((s) => s.toast === "Sent context to agent", 20000, "A: Sent context to agent");
  check(
    a.lastSendContextMessage?.includes("UNIQUE_MCP_BODY_V2") && a.lastSendContextMessage?.includes(NOTION_URL),
    "A: Send to agent included refreshed fetched text and URL",
  );
  {
    const token = JSON.parse(readFileSync(path.join(dataA, "auth.json"), "utf8")).tokens.access_token;
    const readRes = await waitFor(async () => {
      const r = await mcp(token, "t3_thread_read", { threadId: launchedThreadId, maxCharsPerItem: 20000 });
      return JSON.stringify(r).includes("UNIQUE_MCP_BODY_V2") && r;
    }, 20000, "T3 Code thread received sent context message");
    check(!!readRes, "T3 Code: launched thread received the refreshed context via Send to agent");
  }

  // MCP fetch failure from picker falls back cleanly to the link form with a plain one-line reason
  await A.click("ctx-add-btn");
  await A.click("ctx-menu-notion");
  await A.until((s) => s.contextPicker?.source === "notion" && !s.contextPicker.loading && s.contextPicker.hits.length >= 3, 15000, "picker reopened");
  await A.click("ctx-pick-2"); // Failing fetch page
  a = await A.until((s) => s.contextForm?.source === "notion" && typeof s.contextForm.fallbackReason === "string", 15000, "MCP fetch failure fell back to link form");
  check(
    !a.contextPicker && (await A.exists("ctx-fallback-reason")),
    `A: MCP fetch failure fell back to link form with reason ("${a.contextForm.fallbackReason}")`,
  );
  await A.click("ctx-form-cancel");
  await A.until((s) => !s.contextForm, 5000, "fallback form closed");

  // Paste of a URL from connected Notion automatically resolves title & content via adapter
  await A.click("ctx-strip-add");
  await A.click("ctx-menu-link");
  await A.until((s) => s.contextForm?.source === "link", 5000, "link form opened");
  await A.type("in-context-url", NOTION_PASTE_URL);
  await A.click("ctx-form-submit");
  a = await A.until((s) => s.contexts.some((c) => c.url === NOTION_PASTE_URL), 15000, "pasted Notion URL resolved");
  const pastedNotion = a.contexts.find((c) => c.url === NOTION_PASTE_URL);
  const pastedCacheFile = path.join(dataA, "context-cache", `${pastedNotion.id}.md`);
  check(
    pastedNotion.title === "Auth rollout plan" &&
      pastedNotion.via === "mcp" &&
      pastedNotion.docKind === "page" &&
      pastedNotion.hasLocalText === true &&
      readFileSync(pastedCacheFile, "utf8").includes("UNIQUE_PASTE_BODY_V1"),
    "A: pasting a Notion URL while connected resolved title and fetched text through the adapter",
  );
  await A.click(`ctx-del-${pastedNotion.id}`);
  await A.until((s) => !s.contexts.some((c) => c.id === pastedNotion.id), 10000, "pasted Notion item cleaned up");
  check(!existsSync(pastedCacheFile), "A: deleting MCP context item removed its private cached text file");

  // Mismatch warning, link-only add on running thread, and remove sync
  await A.click("ctx-strip-add");
  await A.click("ctx-menu-drive");
  await A.until((s) => s.contextForm, 5000, "add form opened from menu");
  await A.type("in-context-url", "https://github.com/acme/payments-service");
  check(await A.exists("ctx-host-warn"), "A: non-matching host shows non-blocking mismatch warning");
  await A.ctxSnap("3-add-form.png");

  await A.click("ctx-form-submit");
  a = await A.until((s) => s.contexts.some((c) => c.url === "https://github.com/acme/payments-service"), 10000, "extra link added on running thread");
  const extraCtx = a.contexts.find((c) => c.url === "https://github.com/acme/payments-service");
  check(
    extraCtx.source === "GitHub" && extraCtx.title === "payments service" && extraCtx.via === "link" && (await A.exists(`ctx-send-${extraCtx.id}`)),
    "A: extra link saved with derived source GitHub, default title, and offers Send to agent",
  );
  await A.click(`ctx-del-${extraCtx.id}`);
  a = await A.until((s) => !s.contexts.some((c) => c.id === extraCtx.id), 10000, "extra link removed on A");
  b = await B.until((s) => !s.contexts.some((c) => c.id === extraCtx.id), 10000, "extra link removed on B");
  check(
    a.today.includes(`Ava removed payments service from ${CHILD}`),
    "A & B: removing a context item syncs and writes a history entry",
  );

  // Scenario 2b: Agent-MCP context route (live connector fetch, no-connector Figma & Drive folder, zero chat pollution)
  console.log("scenario 2b: agent-MCP context fetch (live connector + no-connector + clean thread)");
  const LIVE_DOCS_URL = "https://context7.com/websites/code_claude";
  const FIGMA_AGENT_URL = "https://www.figma.com/design/xyz789/Onboarding-Flow";
  const DRIVE_FOLDER_URL = "https://drive.google.com/drive/folders/1AbCdEfGhIjKlMnOp";

  // 1. Add menu shows Via agent for agent-routed sources and no dead-end registration prompt on Figma
  await A.click("ctx-strip-add");
  await A.until((s) => s.contextMenu && s.selected === childId, 5000, "A: add context menu opened for agent-MCP");
  await A.agentMcpSnap("01-add-menu-via-agent.png");

  await A.click("ctx-menu-figma");
  a = await A.until((s) => s.contextForm?.source === "figma", 5000, "A: Figma form opened on running card");
  check(
    !a.contextForm?.fallbackReason &&
      !(await A.exists("ctx-fallback-reason")) &&
      a.contextForm?.willAgentFetch === true &&
      (await A.exists("ctx-agent-hint")),
    "A: Figma form on card with agent shows agent-read hint and no dead-end signup prompt",
  );
  await A.type("in-context-url", FIGMA_AGENT_URL);
  await A.agentMcpSnap("02-figma-paste-form.png");

  // 2. Submit Figma link -> card's Claude agent has no Figma connector -> keeps link, plain guidance, never invents text
  await A.click("ctx-form-submit");
  a = await A.until((s) => s.contexts.some((c) => c.url === FIGMA_AGENT_URL), 10000, "A: Figma link attached");
  const figmaAgentId = a.contexts.find((c) => c.url === FIGMA_AGENT_URL).id;
  a = await A.until(
    (s) => {
      const item = s.contexts.find((c) => c.id === figmaAgentId);
      return item && !item.agentFetching && item.agentNote;
    },
    90000,
    "A: agent finished checking Figma connector",
  );
  const figmaAgentCtx = a.contexts.find((c) => c.id === figmaAgentId);
  const figmaCachePath = path.join(dataA, "context-cache", `${figmaAgentId}.md`);
  check(
    figmaAgentCtx.source === "Figma" &&
      figmaAgentCtx.via === "link" &&
      figmaAgentCtx.hasLocalText === false &&
      !existsSync(figmaCachePath) &&
      figmaAgentCtx.agentNote?.kind === "no-connector" &&
      /figma/i.test(figmaAgentCtx.agentNote.message) &&
      /claude/i.test(figmaAgentCtx.agentNote.message) &&
      (await A.exists(`ctx-agent-note-${figmaAgentId}`)) &&
      (await A.exists(`ctx-refresh-${figmaAgentId}`)),
    `A: Figma no-connector kept link with zero fabricated text and plain guidance ("${figmaAgentCtx.agentNote?.message}")`,
  );

  // 3. Submit Google Drive folder link -> no signup prompt, docKind=folder, plain guidance, zero fabricated text
  await A.click("ctx-strip-add");
  await A.click("ctx-menu-drive");
  a = await A.until((s) => s.contextForm?.source === "google-drive", 5000, "A: Drive form opened on running card");
  check(
    !a.contextForm?.fallbackReason && !(await A.exists("ctx-fallback-reason")) && a.contextForm?.willAgentFetch === true,
    "A: Google Drive opens clean form with no signup/client-ID dead end",
  );
  await A.type("in-context-url", DRIVE_FOLDER_URL);
  await A.click("ctx-form-submit");
  a = await A.until((s) => s.contexts.some((c) => c.url === DRIVE_FOLDER_URL), 10000, "A: Drive folder link attached");
  const driveAgentId = a.contexts.find((c) => c.url === DRIVE_FOLDER_URL).id;
  a = await A.until(
    (s) => {
      const item = s.contexts.find((c) => c.id === driveAgentId);
      return item && !item.agentFetching && item.agentNote;
    },
    90000,
    "A: agent finished checking Google Drive connector",
  );
  const driveAgentCtx = a.contexts.find((c) => c.id === driveAgentId);
  const driveCachePath = path.join(dataA, "context-cache", `${driveAgentId}.md`);
  check(
    driveAgentCtx.source === "Google Drive" &&
      driveAgentCtx.docKind === "folder" &&
      driveAgentCtx.via === "link" &&
      driveAgentCtx.hasLocalText === false &&
      !existsSync(driveCachePath) &&
      ["no-connector", "auth-required"].includes(driveAgentCtx.agentNote?.kind) &&
      /google drive|drive/i.test(driveAgentCtx.agentNote.message) &&
      /claude/i.test(driveAgentCtx.agentNote.message) &&
      (await A.exists(`ctx-agent-note-${driveAgentId}`)),
    `A: Google Drive folder kept link with zero fabricated text and plain guidance ("${driveAgentCtx.agentNote?.message}")`,
  );
  await A.reveal(`pane-ctx-row-${driveAgentId}`);
  await A.agentMcpSnap("04-no-connector-figma-drive.png");

  // 4. Clean up A's scenario 2b items before running the Full-access live connector fetch on D
  for (const cleanupId of [driveAgentId, figmaAgentId]) {
    await A.click(`ctx-del-${cleanupId}`);
    await A.until((s) => !s.contexts.some((c) => c.id === cleanupId), 10000, `cleaned up ${cleanupId}`);
  }

  // 5. Real live MCP connector fetch through the card's agent (Full access in T3 Code, arbitrary URL with NO CollabCore adapter)
  {
    const dataD = path.join(tmp, "d-agent-mcp");
    extraDirs.push(dataD);
    mkdirSync(dataD, { recursive: true });
    const D = new App("D", dataD, { COLLABCORE_ROOM_URL: roomUrl });
    apps.push(D);
    D.start();
    await D.until((s) => s.screen === "name", 20000, "D: first run");
    await D.type("in-name", "Dana");
    await D.click("continue");
    await D.until((s) => s.screen === "pick", 5000, "D: pick board");
    await D.type("in-board", `Agent MCP board ${TAG}`);
    await D.click("sharing-opt-none");
    await D.click("create-board");
    await D.until((s) => s.screen === "board" && s.live && s.t3 === "needs-auth", 20000, "D: board open, needs T3 auth");
    await D.click("t3-connect");
    await D.until(
      (s) => s.t3 === "awaiting-approval" && s.webview?.shown && s.webview.current?.startsWith(`${T3_ORIGIN}/connect-agent`),
      30000,
      "D: T3 approval page open",
    );
    await D.webClick("Full access");
    await waitFor(async () => (await D.cmd("web-find Full access")).checked, 10000, "D: Full access chosen");
    await D.webClick("Approve", true);
    let d = await D.until((s) => s.t3 === "connected" && s.projects.includes("No project") && s.modelKeys.includes(MODEL), 30000, "D: connected with Full access");

    // Create & launch a card on claudeAgent/claude-haiku-5-5
    const D_CARD = `Agent MCP card ${TAG}`;
    await D.click("new-thread-empty");
    await D.type("in-title", D_CARD);
    await D.type("in-goal", "Reply with the single word OK.");
    await D.click("dlg-add");
    d = await D.until((s) => D.card(s, D_CARD) && s.selected === D.card(s, D_CARD).id, 10000, "D: card created and selected");
    await D.click("pick-project");
    await D.click(`project-opt-${d.projects.indexOf("No project")}`);
    await D.click("pick-model");
    await D.click(`model-opt-${d.modelKeys.indexOf(MODEL)}`);
    await D.click("launch");
    d = await D.until((s) => D.card(s, D_CARD)?.threadId, 30000, "D: thread launched");
    const dThreadId = D.card(d, D_CARD).threadId;
    extraThreadsToArchive.push({ dataDir: dataD, threadId: dThreadId });
    await D.until((s) => D.card(s, D_CARD)?.status === "Idle", 120000, "D: thread settled idle");

    // Paste an arbitrary URL (no built-in CollabCore adapter) -> Claude fetches real docs via its live Context7 MCP connector
    await D.click("ctx-strip-add");
    await D.click("ctx-menu-link");
    d = await D.until((s) => s.contextForm?.source === "link", 5000, "D: Paste a link form opened");
    check(d.contextForm?.willAgentFetch === true && (await D.exists("ctx-agent-hint")), "D: arbitrary link takes the agent-MCP route");
    await D.type("in-context-url", LIVE_DOCS_URL);
    await D.click("ctx-form-submit");
    d = await D.until((s) => s.contexts.some((c) => c.url === LIVE_DOCS_URL), 10000, "D: arbitrary docs link attached");
    const liveDocsId = d.contexts.find((c) => c.url === LIVE_DOCS_URL).id;
    d = await D.until(
      (s) => {
        const item = s.contexts.find((c) => c.id === liveDocsId);
        return item && !item.agentFetching && (item.via === "mcp" || item.agentNote);
      },
      100000,
      "D: agent finished fetching live docs link via MCP connector",
    );
    const liveDocsCtx = d.contexts.find((c) => c.id === liveDocsId);
    const liveDocsCachePath = path.join(dataD, "context-cache", `${liveDocsId}.md`);
    const liveDocsText = existsSync(liveDocsCachePath) ? readFileSync(liveDocsCachePath, "utf8") : "";
    check(
      liveDocsCtx.via === "mcp" &&
        liveDocsCtx.hasLocalText === true &&
        typeof liveDocsCtx.fetchedAt === "string" &&
        typeof liveDocsCtx.localTextPreview === "string" &&
        liveDocsCtx.localTextPreview.length > 0 &&
        existsSync(liveDocsCachePath) &&
        (statSync(liveDocsCachePath).mode & 0o777) === 0o600 &&
        liveDocsText.length > 100 &&
        /claude/i.test(liveDocsText) &&
        !liveDocsCtx.agentNote &&
        (await D.exists(`ctx-preview-${liveDocsId}`)),
      `D: real Claude MCP connector (Context7) fetched "${liveDocsCtx.title}" (${liveDocsText.length} chars, mode 0o600) with visible text preview`,
    );
    await D.reveal(`pane-ctx-row-${liveDocsId}`);
    await D.agentMcpSnap("03-fetched-via-agent.png");

    // Send agent-fetched context to the card's working thread and verify zero fetch-prompt pollution
    await D.click(`ctx-send-${liveDocsId}`);
    d = await D.until((s) => s.toast === "Sent context to agent", 20000, "D: sent agent-fetched context to card thread");
    check(
      d.lastSendContextMessage?.includes(LIVE_DOCS_URL) && d.lastSendContextMessage?.length > 150,
      "D: Send to agent worked with agent-fetched context text",
    );
    const dToken = JSON.parse(readFileSync(path.join(dataD, "auth.json"), "utf8")).tokens.access_token;
    const readCard = await mcp(dToken, "t3_thread_read", { threadId: dThreadId, maxCharsPerItem: 20000 });
    const rawCard = JSON.stringify(readCard);
    check(
      !rawCard.includes("You are reading an external link to attach as context") && !rawCard.includes("t3_submit_output"),
      "T3 Code: card's working thread stayed completely clean (no fetcher prompt or schema noise)",
    );
    const listed = await mcp(dToken, "t3_thread_list", { allProjects: true, limit: 50 });
    const listedThreads =
      listed?.result?.structuredContent?.threads ??
      (() => {
        try {
          return JSON.parse(listed?.result?.content?.[0]?.text || "{}").threads ?? [];
        } catch {
          return [];
        }
      })();
    const activeFetchers = listedThreads.filter((t) => String(t.title || "").startsWith("Read context:"));
    check(activeFetchers.length === 0, "T3 Code: all ephemeral context-fetcher threads were archived cleanly");
    await D.stop();
  }

  // Board-level shared context view (close panel so board context view is clean)
  await A.click("panel-close");
  await A.until((s) => s.selected === null, 5000, "A closed panel for Board context view");
  await A.click("view-context");
  a = await A.until((s) => s.view === "context", 5000, "A on Context view");
  check(
    (await A.exists("context-view")) &&
      (await A.exists(`board-ctx-row-${notionCtx.id}`)) &&
      !(await A.exists(`board-ctx-row-${figmaCtx.id}`)) &&
      !(await A.exists(`board-ctx-row-${fileCtx.id}`)),
    "A: board-level Context view shows shared items only",
  );
  await A.ctxSnap("6-board-context.png");
  await A.click("view-map");
  await A.until((s) => s.view === "map", 5000, "A back on Map");
  await A.click(`rail-${childId}`);
  await A.until((s) => s.selected === childId, 5000, "A re-selected child");

  await A.snap("4-pane-paired-thread.png");
  await A.shot("e2e-panel-own-A.png");
  await A.click("open-in-t3");
  a = await A.state();
  check(a.lastOpenUrl === A.card(a, CHILD).link, `A: Open in T3 Code hands ${a.lastOpenUrl} to the OS (suppressed in e2e)`);

  console.log("scenario 3: asks and history");
  const lines = (s, title) => s.history.filter((h) => h.card === title).map((h) => h.line);
  await A.click(`rail-${parentId}`);
  await A.until((s) => s.selected === parentId, 5000, "A on the parent");
  await A.click("ask-review");
  await A.click(`ask-to-${b.me.id}`);
  await A.type("in-note", "Does the goal read right?");
  await A.click("ask-send");
  a = await A.until((s) => s.asks.length === 1 && s.asking === null, 10000, "ask sent");
  const askId = a.asks[0].id;
  check(a.asks[0].to === "Ben" && a.asks[0].line === "You asked Ben to review" && (await A.exists(`pane-withdraw-${askId}`)), "A: asked Ben to review the parent, and the pane offers Withdraw");
  b = await B.until((s) => s.forYou[0]?.group === "Needs you" && s.forYou[0].rows[0]?.ask === askId, 10000, "ask in B's For you");
  check(
    b.forYou[0].rows[0].reason.startsWith("Ava asked you to review") && b.forYou[0].rows[0].action === "Review" && b.headline === "One thing needs you" && (await B.exists(`fy-ask-${askId}`)),
    'B: For you puts the ask at the top of "Needs you" with Review',
  );
  await B.click("view-lanes");
  await B.until((s) => s.view === "lanes", 5000, "lanes on B");
  const lane = (await B.cmd(`bounds lane-${b.me.id}`)).bounds;
  const slot = (await B.cmd(`bounds slot-ask-${askId}`)).bounds;
  check(slot && slot[0] >= lane[0] && slot[0] + slot[2] <= lane[0] + lane[2] + 1 && slot[1] > lane[1], "B: the ask sits as a slot at the top of Ben's lane");
  await B.shot("e2e-ask-lane-B.png");
  await B.click(`slot-accept-${askId}`);
  b = await B.until((s) => s.asks.length === 0 && s.selected === parentId, 10000, "B accepted");
  a = await A.until((s) => s.asks.length === 0 && lines(s, PARENT).includes("Ben accepted Ava's ask"), 10000, "accept reached A");
  check(lines(a, PARENT).includes("Ava asked Ben to review"), "B: Review clears the ask on both apps, opens the thread, and history records the ask and the answer");

  await B.click("leave-note");
  await B.type("in-note", "Ping me when the child lands");
  await B.click("ask-send");
  a = await A.until((s) => s.asks.length === 1, 10000, "note on A");
  const noteId = a.asks[0].id;
  check(a.asks[0].line === "Ben left you a note" && a.forYou[0].rows[0]?.ask === noteId && a.forYou[0].rows[0].action === "Got it", "A: Ben's note waits on Ava under \"Needs you\"");
  await B.click(`pane-withdraw-${noteId}`);
  a = await A.until((s) => s.asks.length === 0 && lines(s, PARENT).includes("Ben withdrew a note"), 10000, "note withdrawn");
  check(lines(a, PARENT).includes("Ben left Ava a note"), "B: withdrawing the note clears it for Ava, and history records both");

  await A.click("ask-review");
  await A.click("ask-send");
  b = await B.until((s) => s.asks.length === 1 && s.asks[0].to === null, 10000, "open ask on B");
  const openId = b.asks[0].id;
  await B.click("view-for-you");
  b = await B.until((s) => s.view === "for-you" && s.forYou[0]?.rows[0]?.ask === openId, 5000, "open ask in For you");
  check(b.forYou[0].rows[0].reason.startsWith("Ava asked for a review"), "B: an ask left open to anyone reaches Ben's For you");
  await B.click(`fy-dismiss-${openId}`);
  a = await A.until((s) => s.asks.length === 0 && lines(s, PARENT).includes("Ben passed on Ava's ask"), 10000, "open ask dismissed");
  check(true, "B: Not now dismisses the ask, and history records it");
  check((await B.exists("pane-history")) && (await A.exists("pane-history")), "both panes show the thread's history");
  check(
    ["Ava started this thread", "Ava connected it to T3 Code"].every((l) => lines(a, PARENT).includes(l) && lines(a, CHILD).includes(l)),
    "A: history has who started each thread and connected it to T3 Code",
  );
  await A.click("panel-close");
  await A.click("view-for-you");
  a = await A.until((s) => s.view === "for-you" && s.selected === null, 5000, "A on For you");
  check((await A.exists("today")) && a.today[0] === `Ben passed on Ava's ask on ${PARENT}` && a.today.includes(`Ava started ${PARENT}`), "A: For you shows today's board history beside it, newest first");
  await A.shot("e2e-today-A.png");
  await A.click(`rail-${childId}`);
  await A.until((s) => s.selected === childId, 5000, "A back on the child");

  console.log("scenario 4: finish");
  await A.click("mark-done");
  await A.until((s) => s.finishing && A.card(s, CHILD)?.id === s.finishing, 5000, "A: done asks for a summary");
  check(await A.exists("in-summary"), "A: Mark done asks for a summary first");
  await A.click("done-confirm");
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
  check(lines(b, CHILD).includes("Ava marked it done") && lines(b, PARENT).includes("Ben passed on Ava's ask"), "B: history survives the restart, with Ava marking the child done");

  console.log("scenario 5: T3 Code inside the panel");
  const page = (card) => card.link.replace(/^t3code:\/\/threads\//, `${T3_ORIGIN}/`);
  a = await A.state();
  const [parentCard, childCard] = [A.card(a, PARENT), A.card(a, CHILD)];
  check(a.view === "map", "A: opens on the Map again after the restart");
  await A.click("view-map");
  a = await A.until((s) => s.view === "map", 5000, "map view after the restart");
  const rects = async () => Promise.all(a.cards.map(async (c) => (await A.cmd(`bounds card-${c.id}`)).bounds));
  let tree = await rects();
  for (let i = 0; i < 40; i++) {
    await sleep(250);
    const next = await rects();
    const same = JSON.stringify(next) === JSON.stringify(tree);
    tree = next;
    if (same) break;
  }
  const [cx0, cy0, cw] = (await A.state()).canvas;
  const newThread = (await A.cmd("bounds new-thread")).bounds;
  const [left, right] = [Math.min(...tree.map((r) => r[0])), Math.max(...tree.map((r) => r[0] + r[2]))];
  const [top, bottom] = [Math.min(...tree.map((r) => r[1])), Math.max(...tree.map((r) => r[1] + r[3]))];
  const hits = tree.filter((r) => r[0] < newThread[0] + newThread[2] && r[0] + r[2] > newThread[0] && r[1] < newThread[1] + newThread[3] && r[1] + r[3] > newThread[1]);
  check(top - cy0 >= 60 && top - cy0 <= 100, `A: opening Map puts the tree's top row ${Math.round(top - cy0)}px under the canvas top (label, then about 48px)`);
  check(Math.abs((left + right) / 2 - (cx0 + cw / 2)) < 3 && left >= cx0 && right <= cx0 + cw, `A: the tree is centred in the ${cw}px canvas (x ${Math.round(left)}..${Math.round(right)})`);
  check(hits.length === 0 && bottom <= newThread[1], `A: no card reaches the New thread button (lowest card edge ${Math.round(bottom)}, button top ${Math.round(newThread[1])})`);
  await A.click(`rail-${parentCard.id}`);
  a = await A.until((s) => s.webview?.requested === page(parentCard) && s.webview.shown && s.webview.current?.startsWith(page(parentCard)), 20000, "parent's T3 Code page shown");
  check(!a.webview.current.includes("/pair") && !(await A.exists("pane-connect")), "A: after a restart the web view is still signed in (no pairing page)");
  const view = (await A.cmd("bounds thread-view")).bounds;
  const win = (await A.cmd("bounds root")).bounds;
  const centre = (await A.cmd("bounds canvas")).bounds;
  check(
    view[2] >= 359 && view[0] >= centre[0] + centre[2] && Math.abs(view[0] + view[2] - win[2]) < 2,
    `A: own attached card shows ${a.webview.requested} (page now at ${a.webview.current}) in a ${view[2]}x${view[3]} view from the end of the map (x ${centre[0] + centre[2]}) to the window edge (${win[2]})`,
  );
  const panel = (await A.cmd("bounds panel")).bounds;
  const summary = (await A.cmd("bounds pane-summary")).bounds;
  check(view[3] >= panel[3] * 0.55 - 1, `A: the T3 Code view is ${Math.round(view[3])}px of the ${Math.round(panel[3])}px pane (${Math.round((view[3] / panel[3]) * 100)}%, at least 55%)`);
  check(summary[1] + summary[3] <= view[1] && view[1] + view[3] <= panel[1] + panel[3] + 1, `A: the scrolling summary ends at y ${Math.round(summary[1] + summary[3])}, above the view (y ${Math.round(view[1])}), inside the pane`);
  await A.shot("e2e-embedded-A.png");
  await A.click(`rail-${childCard.id}`);
  a = await A.until((s) => s.webview?.requested === page(childCard) && s.webview.shown, 20000, "child's T3 Code page shown");
  check(true, `A: switching to the child in the rail loads ${a.webview.requested}`);
  await B.click(`rail-${parentCard.id}`);
  b = await B.until((s) => s.selected === parentCard.id, 5000, "B opened Ava's card");
  check(b.webview === null && !(await B.exists("thread-view")), "B: Ava's card keeps the summary panel, no T3 Code view");
  await A.click("panel-close");
  a = await A.until((s) => s.selected === null && s.webview && !s.webview.shown, 5000, "T3 Code view hidden");
  check(true, "A: closing the panel hides the T3 Code view");

  console.log("scenario: the paste screen still works when the link cannot be made");
  const C = new App("C", dataC, { COLLABCORE_ROOM_URL: roomUrl, COLLABCORE_T3_CLI: path.join(tmp, "no-such-t3") });
  apps.push(C);
  C.start();
  await C.until((s) => s.screen === "name", 20000, "first run");
  await C.type("in-name", "Cy");
  await C.click("continue");
  await C.until((s) => s.screen === "pick", 5000, "pick a board");
  await C.type("in-board", `Paste board ${TAG}`);
  await C.click("sharing-opt-none");
  await C.click("create-board");
  await C.until((s) => s.screen === "board" && s.t3 === "needs-auth", 20000, "C: T3 Code not connected yet");
  await C.click("t3-connect");
  let c = await C.until((s) => s.t3 === "needs-link", 30000, "C: connect screen");
  check(c.connectError === NO_AUTO_LINK && (await C.exists("in-t3-link")) && (await C.exists("t3-link-connect")) && (await C.exists("connect-cancel")), `C: with no t3 command the connect screen asks for a pasted link ("${c.connectError}")`);
  await C.snap("1-connect-screen.png");
  await C.type("in-t3-link", `${T3_ORIGIN}/pair#token=ZZZZZZZZZZZZ`);
  await C.click("t3-link-connect");
  c = await C.until((s) => s.t3 === "needs-link" && s.connectError === LINK_EXPIRED, 20000, "a wrong link is refused");
  check(true, `C: a wrong link says "${c.connectError}"`);
  await C.type("in-t3-link", pairingLink());
  await C.click("t3-link-connect");
  await C.until((s) => s.t3 === "awaiting-approval" && s.webview?.shown && s.webview.current?.startsWith(`${T3_ORIGIN}/connect-agent`), 30000, "approval page from a pasted link");
  check(true, "C: a pasted link still reaches T3 Code's approval page");
  await C.click("connect-cancel");
  await C.until((s) => s.t3 !== "awaiting-approval", 10000, "C: cancelled");
  await C.stop();

  // ---- scenario 6: Direct sharing (peer-to-peer, zero server storage/relay, offline line, hash mismatch) ----
  console.log("scenario 6: direct content sharing (peer to peer)");
  await A.stop();
  await B.stop();
  tcpTap = await startTcpTap(roomPort);
  const dataDA = path.join(tmp, "da");
  const dataDB = path.join(tmp, "db");
  mkdirSync(dataDA);
  mkdirSync(dataDB);
  extraDirs.push(dataDA, dataDB);
  // Reuse the OAuth token A obtained against fakeMcp in scenario 2a so DA fetches live from fakeMcp.
  copyFileSync(path.join(dataA, "context-auth.json"), path.join(dataDA, "context-auth.json"));

  const DA = new App("DA", dataDA, { COLLABCORE_ROOM_URL: tcpTap.url, COLLABCORE_MCP_NOTION_URL: fakeMcp.url, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
  const DB = new App("DB", dataDB, { COLLABCORE_ROOM_URL: tcpTap.url, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
  apps.push(DA, DB);
  DA.start();
  DB.start();

  await DA.until((s) => s.screen === "name", 20000, "DA first run");
  await DA.type("in-name", "Ava");
  await DA.click("continue");
  await DA.until((s) => s.screen === "pick", 5000, "DA pick board");
  await DA.type("in-board", `Direct board ${TAG}`);
  await DA.click("sharing-opt-direct");
  let da = await DA.until((s) => s.createSharingMode === "direct", 5000, "DA selected direct sharing");
  await DA.sharingSnap("1-mode-choice.png");
  await DA.click("create-board");
  da = await DA.until((s) => s.screen === "board" && s.live, 20000, "DA direct board open");
  check(da.sharingMode === "direct" && !da.hasSharingKey && !da.shareLink.includes("&k="), "DA: created Direct board with no server encryption key in link");

  await DB.until((s) => s.screen === "name", 20000, "DB first run");
  await DB.type("in-name", "Ben");
  await DB.click("continue");
  await DB.until((s) => s.screen === "pick", 5000, "DB pick board");
  await DB.type("in-link", da.shareLink);
  await DB.click("join-board");
  let db = await DB.until((s) => s.screen === "board" && s.live && s.online.includes("Ava"), 20000, "DB joined direct board");
  await DA.until((s) => s.online.includes("Ben"), 15000, "DA sees Ben online");

  // DA creates a thread, adds a fetched Notion item (board-scoped) and a file (thread-scoped)
  await DA.click("view-map");
  await DA.until((s) => s.view === "map", 5000, "DA on map");
  await DA.click("new-thread");
  await DA.type("in-title", "Direct sharing thread");
  await DA.type("in-goal", "Share specs directly with Ben");
  await DA.click("dlg-add");
  da = await DA.until((s) => s.cards.some((c) => c.title === "Direct sharing thread"), 10000, "DA thread created");
  const directCard = da.cards.find((c) => c.title === "Direct sharing thread");

  await DA.click("board-ctx-add");
  await DA.click("ctx-menu-notion");
  await DA.until((s) => s.contextPicker?.source === "notion" && !s.contextPicker.loading && s.contextPicker.hits.length >= 2, 15000, "DA picker loaded");
  await DA.click("ctx-pick-0");
  da = await DA.until((s) => s.contexts.some((c) => c.via === "mcp" && c.hasLocalText), 15000, "DA fetched Notion item");
  const directNotion = da.contexts.find((c) => c.via === "mcp");

  const directPdfPath = path.join(tmp, "direct-spec.pdf");
  const directPdfBytes = Buffer.from("%PDF-1.4\n% UNIQUE_DIRECT_PDF_MARKER_987654\n" + "D".repeat(48 * 1024) + "\n%%EOF\n");
  writeFileSync(directPdfPath, directPdfBytes);
  const directFileRes = await DA.cmd(`add-file ${directPdfPath}`);
  check(directFileRes.ok, "DA: added file for direct sharing");
  da = await DA.until((s) => s.contexts.some((c) => c.id === directFileRes.id), 10000, "DA file synced");
  const directFile = da.contexts.find((c) => c.id === directFileRes.id);
  da = await DA.until(
    (s) => s.contexts.find((c) => c.id === directNotion.id)?.shared && s.contexts.find((c) => c.id === directFile.id)?.shared,
    10000,
    "DA shared both items",
  );
  check(
    !(await DA.exists(`ctx-share-${directNotion.id}`)) &&
      !(await DA.exists(`ctx-share-${directFile.id}`)) &&
      !(await DA.exists(`ctx-unshare-${directNotion.id}`)) &&
      !(await DA.exists(`ctx-unshare-${directFile.id}`)),
    "DA: a Direct board shares added items with no Share click",
  );
  await DA.sharingSnap("2-owner-shared-item.png");
  if (OWNER_FIXED_SHOT) {
    await DA.snapTo(path.dirname(OWNER_FIXED_SHOT), path.basename(OWNER_FIXED_SHOT));
  }
  {
    const panelB = (await DA.cmd("bounds panel")).bounds;
    const sumB = (await DA.cmd("bounds pane-summary")).bounds;
    const actB = (await DA.cmd("bounds pane-actions")).bounds;
    const markB = (await DA.cmd("bounds mark-done")).bounds;
    const dropB = (await DA.cmd("bounds card-more")).bounds; // Drop sits behind ⋯
    check(
      panelB &&
        sumB &&
        actB &&
        markB &&
        dropB &&
        actB[1] >= sumB[1] + sumB[3] - 1 &&
        markB[1] >= actB[1] &&
        markB[1] + markB[3] <= actB[1] + actB[3] + 1 &&
        dropB[1] + dropB[3] <= panelB[1] + panelB[3] + 1,
      "DA: owner pane action row (Mark done, ⋯) stays pinned and unclipped below shared items",
    );
  }

  // DB opens Ava's thread and sees Get buttons on both items
  await DB.until(
    (s) => s.contexts.find((c) => c.id === directNotion.id)?.shared && s.contexts.find((c) => c.id === directFile.id)?.shared,
    10000,
    "DB sees shared flags",
  );
  await DB.click(`rail-${directCard.id}`);
  db = await DB.until((s) => s.selected === directCard.id, 5000, "DB opened Ava's thread");
  // DB gets both items directly peer-to-peer from DA with no click
  db = await DB.until(
    (s) =>
      s.contexts.find((c) => c.id === directNotion.id)?.fetchState === "ready" &&
      s.contexts.find((c) => c.id === directFile.id)?.fetchState === "ready",
    20000,
    "DB fetched both items directly from DA",
  );
  check(
    !(await DB.exists(`ctx-get-${directNotion.id}`)) && !(await DB.exists(`ctx-get-${directFile.id}`)),
    "DB: both shared items arrived on their own, with no Get click and no Get button",
  );
  await DB.sharingSnap("3-teammate-get-action.png");
  const daNotionCache = path.join(dataDA, "context-cache", `${directNotion.id}.md`);
  const dbNotionCache = path.join(dataDB, "context-cache", `${directNotion.id}.md`);
  const dbDirectFile = db.contexts.find((c) => c.id === directFile.id);
  check(
    existsSync(dbNotionCache) &&
      (statSync(dbNotionCache).mode & 0o777) === 0o600 &&
      Buffer.compare(readFileSync(daNotionCache), readFileSync(dbNotionCache)) === 0,
    "DB: direct-fetched Notion text matches byte-for-byte with mode 0o600",
  );
  check(
    dbDirectFile.localPath &&
      existsSync(dbDirectFile.localPath) &&
      (statSync(dbDirectFile.localPath).mode & 0o777) === 0o600 &&
      Buffer.compare(directPdfBytes, readFileSync(dbDirectFile.localPath)) === 0,
    "DB: direct-fetched file matches byte-for-byte with mode 0o600",
  );

  // DB creates its own thread and verifies its launch message contains the fetched Notion text
  await DB.click("view-map");
  await DB.until((s) => s.view === "map", 5000, "DB on map");
  await DB.click("new-thread");
  await DB.type("in-title", "Ben direct follow-up");
  await DB.type("in-goal", "Use Ava's shared spec");
  await DB.click("dlg-add");
  db = await DB.until((s) => s.selectedLaunchPreview?.includes("UNIQUE_MCP_BODY_V2"), 10000, "DB launch message includes shared Notion text");
  check(db.selectedLaunchPreview.includes("UNIQUE_MCP_BODY_V2"), "DB: launch message includes direct-fetched Notion text");

  // Assert room SQLite storage AND room WebSocket traffic contain ZERO content bytes!
  const roomStorageFiles = listFilesRecursive(path.join(tmp, "room"));
  const roomStorageHasContent = roomStorageFiles.some((f) => {
    const buf = readFileSync(f);
    return buf.includes(Buffer.from("UNIQUE_MCP_BODY_V2")) || buf.includes(Buffer.from("UNIQUE_DIRECT_PDF_MARKER_987654"));
  });
  check(
    tcpTap.byteCount() > 0 &&
      !tcpTap.contains("UNIQUE_MCP_BODY_V2") &&
      !tcpTap.contains("UNIQUE_DIRECT_PDF_MARKER_987654") &&
      !roomStorageHasContent,
    "Direct mode: room storage and room WebSocket traffic contain zero content bytes",
  );
  check(
    !tcpTap.contains("?secret=") && (tcpTap.contains("Authorization: Bearer ") || tcpTap.contains("authorization: Bearer ")),
    "Room WebSocket auth uses Authorization Bearer header and never puts ?secret= in URL",
  );

  // Hash mismatch rejection: DA adds another file, DB fetches it on its own, then we publish a mismatched hash and DB rejects it
  const tamperPath = path.join(tmp, "tamper.pdf");
  const tamperBytes = Buffer.from("%PDF-1.4\n% TAMPER_TEST_PAYLOAD\n%%EOF\n");
  writeFileSync(tamperPath, tamperBytes);
  const tamperRes = await DA.cmd(`add-file ${tamperPath}`);
  await DA.until((s) => s.contexts.find((c) => c.id === tamperRes.id)?.shared, 10000, "tamper file added and shared");
  await DB.until((s) => s.contexts.find((c) => c.id === tamperRes.id)?.fetchState === "ready", 20000, "DB fetched tamper file under its real hash");
  const { roomId: directRoomId, secret: directSecret } = parseRoomLink(da.shareLink);
  await sendRawWsOp(roomPort, directRoomId, directSecret, da.me, {
    op: "context.share",
    id: tamperRes.id,
    shared: true,
    sharedSize: tamperBytes.length,
    sharedHash: "0".repeat(64),
  }, memberSecretOf(DA));
  db = await DB.until((s) => s.contexts.find((c) => c.id === tamperRes.id)?.fetchError?.includes("discarded"), 15000, "DB rejected hash mismatch");
  const dbTamperCtx = db.contexts.find((c) => c.id === tamperRes.id);
  await DB.click(`rail-${directCard.id}`);
  check(
    dbTamperCtx.fetchState === "available" &&
      JSON.parse(readFileSync(path.join(dataDB, "fetched-context.json"), "utf8"))[tamperRes.id] !== "0".repeat(64) &&
      (await DB.exists(`ctx-get-${tamperRes.id}`)),
    `DB: hash mismatch rejected and discarded, one Retry control left ("${dbTamperCtx.fetchError}")`,
  );

  // The tampered item stays un-fetched on DB, so it shows the offline line once DA quits (wait out the mismatch toast first)
  await sleep(6500);

  // Quit DA -> DB sees the exact offline line for un-fetched shared item
  await DA.stop();
  db = await DB.until(
    (s) => !s.online.includes("Ava") && s.contexts.find((c) => c.id === tamperRes.id)?.fetchState === "unavailable",
    15000,
    "DB sees Ava offline",
  );
  const offlineReason = db.contexts.find((c) => c.id === tamperRes.id)?.fetchReason;
  check(
    offlineReason === "Ava is offline. You can get this when they are back." && (await DB.exists(`ctx-unavail-${tamperRes.id}`)),
    `DB: offline line reads "${offlineReason}"`,
  );
  await DB.sharingSnap("4-teammate-offline-line.png");
  await DB.stop();
  await tcpTap.close();
  tcpTap = null;

  // ---- scenario 7: Stored encrypted sharing (upgrade from Not shared, old link, ciphertext in R2, offline get, unshare delete, non-member 403) ----
  console.log("scenario 7: stored encrypted content sharing");
  const dataSA = path.join(tmp, "sa");
  const dataSBOld = path.join(tmp, "sb-old");
  const dataSB = path.join(tmp, "sb");
  mkdirSync(dataSA);
  mkdirSync(dataSBOld);
  mkdirSync(dataSB);
  extraDirs.push(dataSA, dataSBOld, dataSB);
  copyFileSync(path.join(dataA, "context-auth.json"), path.join(dataSA, "context-auth.json"));

  let SA = new App("SA", dataSA, { COLLABCORE_ROOM_URL: roomUrl, COLLABCORE_MCP_NOTION_URL: fakeMcp.url, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
  apps.push(SA);
  SA.start();
  await SA.until((s) => s.screen === "name", 20000, "SA first run");
  await SA.type("in-name", "Ava");
  await SA.click("continue");
  await SA.until((s) => s.screen === "pick", 5000, "SA pick board");
  await SA.type("in-board", `Stored board ${TAG}`);
  // Pick "Not shared" (Direct is the default) and upgrade once inside the board!
  await SA.click("sharing-opt-none");
  await SA.click("create-board");
  let sa = await SA.until((s) => s.screen === "board" && s.live, 20000, "SA not-shared board open");
  check(sa.sharingMode === "none", "SA: new board starts as Not shared");

  // Upgrade once from Not shared -> Stored, encrypted
  await SA.click("view-context");
  await SA.click("board-sharing-enable");
  await SA.click("board-sharing-opt-stored");
  await SA.click("board-sharing-confirm");
  sa = await SA.until((s) => s.sharingMode === "stored" && s.hasSharingKey, 10000, "SA upgraded board to Stored");
  const storedLink = sa.shareLink;
  const oldStoredLink = storedLink.split("&k=")[0];
  const { roomId: storedRoomId, secret: storedSecret, key: storedKey } = parseRoomLink(storedLink);
  check(!!storedKey && storedKey.length === 43 && !(await SA.exists("board-sharing-enable")), "SA: Stored mode set once, key in link fragment, mode picker locked");

  // Attempt to change mode from stored -> direct via WS must be rejected
  await sendRawWsOp(roomPort, storedRoomId, storedSecret, sa.me, { op: "board.sharing", mode: "direct" }, memberSecretOf(SA));
  sa = await SA.state();
  check(sa.sharingMode === "stored", "Room: mode cannot be changed once set");

  // SA adds a thread, fetched Notion item, and file, and shares both
  await SA.click("view-map");
  await SA.click("new-thread");
  await SA.type("in-title", "Stored sharing thread");
  await SA.type("in-goal", "Share encrypted specs for offline teammates");
  await SA.click("dlg-add");
  sa = await SA.until((s) => s.cards.some((c) => c.title === "Stored sharing thread"), 10000, "SA thread created");
  const storedCard = sa.cards.find((c) => c.title === "Stored sharing thread");

  await SA.click("board-ctx-add");
  await SA.click("ctx-menu-notion");
  await SA.until((s) => s.contextPicker?.source === "notion" && !s.contextPicker.loading && s.contextPicker.hits.length >= 2, 15000, "SA picker loaded");
  await SA.click("ctx-pick-0");
  sa = await SA.until((s) => s.contexts.some((c) => c.via === "mcp" && c.hasLocalText), 15000, "SA fetched Notion item");
  const storedNotion = sa.contexts.find((c) => c.via === "mcp");

  const storedPdfPath = path.join(tmp, "stored-spec.pdf");
  const storedPdfBytes = Buffer.from("%PDF-1.4\n% UNIQUE_STORED_PDF_MARKER_123456\n" + "S".repeat(48 * 1024) + "\n%%EOF\n");
  writeFileSync(storedPdfPath, storedPdfBytes);
  const storedFileRes = await SA.cmd(`add-file ${storedPdfPath}`);
  sa = await SA.until((s) => s.contexts.some((c) => c.id === storedFileRes.id), 10000, "SA file synced");
  const storedFile = sa.contexts.find((c) => c.id === storedFileRes.id);

  await SA.click(`ctx-share-${storedNotion.id}`);
  await SA.click(`ctx-share-${storedFile.id}`);
  sa = await SA.until(
    (s) => s.contexts.find((c) => c.id === storedNotion.id)?.shared && s.contexts.find((c) => c.id === storedFile.id)?.shared,
    15000,
    "SA uploaded & shared both items",
  );

  // Assert R2 blobs on disk are ciphertext (no plaintext substrings!)
  const r2Blobs = listFilesRecursive(path.join(tmp, "room", "v3", "r2")).filter((f) => f.includes(`${path.sep}blobs${path.sep}`));
  const r2HasPlaintext = r2Blobs.some((f) => {
    const buf = readFileSync(f);
    return buf.includes(Buffer.from("UNIQUE_MCP_BODY_V2")) || buf.includes(Buffer.from("UNIQUE_STORED_PDF_MARKER_123456"));
  });
  check(r2Blobs.length >= 2 && !r2HasPlaintext, `Stored mode: ${r2Blobs.length} R2 blobs on disk are encrypted ciphertext (no plaintext)`);

  // Non-member request to R2 endpoint is refused (403)
  const nonMemberRes = await fetch(`${roomUrl}/rooms/${storedRoomId}/content/${storedNotion.id}`, {
    method: "GET",
    headers: { Authorization: `Bearer ${storedSecret}`, "X-Member-Id": "not-a-member" },
  });
  check(nonMemberRes.status === 403, "Stored mode: non-member R2 request refused (403)");

  // Old invite link (without #...&k=) still joins the board and shows unavailable reason
  const SBOld = new App("SBOld", dataSBOld, { COLLABCORE_ROOM_URL: roomUrl, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
  apps.push(SBOld);
  SBOld.start();
  await SBOld.until((s) => s.screen === "name", 20000, "SBOld first run");
  await SBOld.type("in-name", "OldLinkUser");
  await SBOld.click("continue");
  await SBOld.until((s) => s.screen === "pick", 5000, "SBOld pick board");
  await SBOld.type("in-link", oldStoredLink);
  await SBOld.click("join-board");
  const sbOld = await SBOld.until((s) => s.screen === "board" && s.live && s.contexts.some((c) => c.id === storedNotion.id), 20000, "SBOld joined via old link");
  check(
    sbOld.sharingMode === "stored" &&
      !sbOld.hasSharingKey &&
      sbOld.contexts.find((c) => c.id === storedNotion.id)?.fetchState === "unavailable" &&
      typeof sbOld.contexts.find((c) => c.id === storedNotion.id)?.fetchReason === "string",
    `Stored mode: old invite link without key still joins and shows reason ("${sbOld.contexts.find((c) => c.id === storedNotion.id)?.fetchReason}")`,
  );
  // Non-owner cannot share or unshare someone else's item
  await sendRawWsOp(roomPort, storedRoomId, storedSecret, sbOld.me, { op: "context.share", id: storedNotion.id, shared: false }, memberSecretOf(SBOld));
  sa = await SA.state();
  check(sa.contexts.find((c) => c.id === storedNotion.id)?.shared === true, "Stored mode: non-owner cannot unshare Ava's item");
  await SBOld.stop();

  // SA goes offline; SB joins with full invite link (including #...&k=) and STILL gets both items!
  await SA.stop();
  const SB = new App("SB", dataSB, { COLLABCORE_ROOM_URL: roomUrl, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
  apps.push(SB);
  SB.start();
  await SB.until((s) => s.screen === "name", 20000, "SB first run");
  await SB.type("in-name", "Ben");
  await SB.click("continue");
  await SB.until((s) => s.screen === "pick", 5000, "SB pick board");
  await SB.type("in-link", storedLink);
  await SB.click("join-board");
  let sb = await SB.until((s) => s.screen === "board" && s.live && !s.online.includes("Ava"), 20000, "SB joined stored board while Ava offline");
  await SB.click(`rail-${storedCard.id}`);
  await SB.until((s) => s.selected === storedCard.id, 5000, "SB opened Ava's thread while offline");
  sb = await SB.until(
    (s) =>
      s.contexts.find((c) => c.id === storedNotion.id)?.fetchState === "ready" &&
      s.contexts.find((c) => c.id === storedFile.id)?.fetchState === "ready",
    20000,
    "SB got both stored items while Ava offline",
  );
  const saNotionCache = path.join(dataSA, "context-cache", `${storedNotion.id}.md`);
  const sbNotionCache = path.join(dataSB, "context-cache", `${storedNotion.id}.md`);
  const sbStoredFile = sb.contexts.find((c) => c.id === storedFile.id);
  check(
    existsSync(sbNotionCache) &&
      (statSync(sbNotionCache).mode & 0o777) === 0o600 &&
      Buffer.compare(readFileSync(saNotionCache), readFileSync(sbNotionCache)) === 0 &&
      sbStoredFile.localPath &&
      (statSync(sbStoredFile.localPath).mode & 0o777) === 0o600 &&
      Buffer.compare(storedPdfBytes, readFileSync(sbStoredFile.localPath)) === 0,
    "SB: got and decrypted both stored items while Ava was offline (bytes match, mode 0o600)",
  );

  // Restart SA and unshare Notion item -> R2 object is deleted!
  SA = new App("SA2", dataSA, { COLLABCORE_ROOM_URL: roomUrl, COLLABCORE_MCP_NOTION_URL: fakeMcp.url, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
  apps.push(SA);
  SA.start();
  await SA.until((s) => s.screen === "board" && s.live, 20000, "SA restarted");
  await SA.click(`rail-${storedCard.id}`);
  await SA.click(`ctx-unshare-${storedNotion.id}`);
  await SB.until((s) => !s.contexts.find((c) => c.id === storedNotion.id)?.shared, 10000, "SB sees unshare");
  const getAfterUnshare = await fetch(`${roomUrl}/rooms/${storedRoomId}/content/${storedNotion.id}`, {
    method: "GET",
    headers: { Authorization: `Bearer ${storedSecret}`, "X-Member-Id": sb.me.id },
  });
  check(getAfterUnshare.status === 404, "Stored mode: unshare deleted stored R2 object (404)");
  await SA.stop();
  await SB.stop();

  // ---- Scenario 8: Production readiness (Direct lookup, offline resilience, sleep/wake, fragmented proxy & idle CPU,
  //      unreachable startup, corrupt rooms.json recovery, slow/failing/huge Notion & aborted R2 off main thread, protocol refusal) ----
  const prodCleanups = [];
  const startCtrlProxy = (targetPort, opts = {}) => {
    let paused = false;
    let dropNew = false;
    let abortContentMidway = false;
    const fragment = !!opts.fragment;
    const sockets = new Set();
    const server = createServer((client) => {
      if (dropNew) {
        client.destroy();
        return;
      }
      const upstream = createConnection({ host: "127.0.0.1", port: targetPort });
      sockets.add(client);
      sockets.add(upstream);
      const end = () => {
        sockets.delete(client);
        sockets.delete(upstream);
        client.destroy();
        upstream.destroy();
      };
      client.on("error", end);
      upstream.on("error", end);
      client.on("close", end);
      upstream.on("close", end);
      let seenReqBytes = 0;
      let isContentReq = false;
      client.on("data", (d) => {
        if (paused) return;
        if (abortContentMidway) {
          if (seenReqBytes === 0 && d.toString("latin1").includes("/content/")) isContentReq = true;
          seenReqBytes += d.length;
          if (isContentReq && seenReqBytes > 128) {
            end();
            return;
          }
        }
        if (!upstream.destroyed) upstream.write(d);
      });
      // Preserve strict TCP byte order while fragmenting into small delayed chunks (including a >100ms mid-frame pause).
      const fragQueue = [];
      let draining = false;
      let chunkIndex = 0;
      const drainFrag = async () => {
        if (draining) return;
        draining = true;
        try {
          while (fragQueue.length > 0 && !client.destroyed) {
            const buf = fragQueue.shift();
            let off = 0;
            while (off < buf.length && !client.destroyed) {
              const stopAt = Math.min(off + 16, buf.length);
              if (!paused) client.write(buf.subarray(off, stopAt));
              off = stopAt;
              chunkIndex++;
              // Pause 120ms periodically (> read timeout) to prove partial-frame reads survive SO_RCVTIMEO cleanly.
              await sleep(chunkIndex % 12 === 0 ? 120 : 8);
            }
          }
        } finally {
          draining = false;
        }
      };
      upstream.on("data", (d) => {
        if (paused) return;
        if (fragment) {
          fragQueue.push(Buffer.from(d));
          drainFrag();
        } else if (!client.destroyed) {
          client.write(d);
        }
      });
    });
    return new Promise((resolve) => {
      server.listen(0, "127.0.0.1", () => {
        const ctl = {
          port: server.address().port,
          url: `http://127.0.0.1:${server.address().port}`,
          setPaused(v) { paused = v; },
          setDropNew(v) { dropNew = v; },
          setAbortContentMidway(v) { abortContentMidway = v; },
          killActive() {
            for (const s of sockets) s.destroy();
            sockets.clear();
          },
          close() {
            for (const s of sockets) s.destroy();
            return new Promise((r) => server.close(() => r()));
          },
        };
        prodCleanups.push(() => ctl.close());
        resolve(ctl);
      });
    });
  };

  const startLocalStun = () =>
    new Promise((resolve) => {
      let hits = 0;
      const sock = dgram.createSocket("udp4");
      sock.on("message", (msg, rinfo) => {
        if (msg.length >= 20 && msg[0] === 0x00 && msg[1] === 0x01) {
          hits++;
          const res = Buffer.alloc(32);
          res[0] = 0x01;
          res[1] = 0x01; // Binding Success Response
          res.writeUInt16BE(12, 2); // message length
          res.writeUInt32BE(0x2112a442, 4); // magic cookie
          msg.copy(res, 8, 8, 20); // transaction id
          res.writeUInt16BE(0x0020, 20); // XOR-MAPPED-ADDRESS
          res.writeUInt16BE(8, 22);
          res[24] = 0x00;
          res[25] = 0x01; // IPv4
          res.writeUInt16BE(rinfo.port ^ 0x2112, 26);
          const octets = rinfo.address.split(".").map(Number);
          res[28] = octets[0] ^ 0x21;
          res[29] = octets[1] ^ 0x12;
          res[30] = octets[2] ^ 0xa4;
          res[31] = octets[3] ^ 0x42;
          sock.send(res, rinfo.port, rinfo.address);
        }
      });
      sock.bind(0, "127.0.0.1", () => {
        const port = sock.address().port;
        const ctl = {
          addr: `127.0.0.1:${port}`,
          hits: () => hits,
          close: () => new Promise((r) => sock.close(() => r())),
        };
        prodCleanups.push(() => ctl.close());
        resolve(ctl);
      });
    });

  const cpuSecs = (pid) => {
    const out = execFileSync("ps", ["-o", "cputime=", "-p", String(pid)], { encoding: "utf8" }).trim();
    const parts = out.split(":").map(Number);
    return parts.length === 3 ? parts[0] * 3600 + parts[1] * 60 + parts[2] : parts[0] * 60 + parts[1];
  };

  try {
    // 8a. Part C: Direct lookup UI (custom server + local UDP STUN responder + "None, same network only") + screenshot
    const stunSrv = await startLocalStun();
    const dataDL1 = path.join(tmp, "dl1");
    const dataDL2 = path.join(tmp, "dl2");
    extraDirs.push(dataDL1, dataDL2);
    const DL1 = new App("DL1", dataDL1, { COLLABCORE_ROOM_URL: roomUrl, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
    apps.push(DL1);
    DL1.start();
    await DL1.until((s) => s.screen === "name", 20000, "DL1 name");
    await DL1.type("in-name", "Nora");
    await DL1.click("continue");
    await DL1.until((s) => s.screen === "pick", 5000, "DL1 pick");
    await DL1.type("in-board", "Direct Lookup Board");
    await DL1.click("sharing-opt-direct");
    await DL1.until(async () => (await DL1.exists("direct-lookup-opt-custom")) && (await DL1.exists("direct-lookup-opt-none")), 5000, "Direct lookup choices shown");
    await DL1.click("direct-lookup-opt-custom");
    await DL1.type("in-direct-lookup", stunSrv.addr);
    await DL1.prodSnap("direct-lookup-choice.png");
    await DL1.click("create-board");
    let dl1 = await DL1.until((s) => s.screen === "board" && s.live && s.sharingMode === "direct", 20000, "DL1 created custom-lookup direct board");
    check(
      dl1.directLookup?.kind === "custom" && dl1.directLookup?.server === stunSrv.addr && dl1.version === "0.2.0",
      "Part C: Direct board stores custom lookup server and reports version 0.2.0",
    );
    await DL1.click("view-context");
    await DL1.until(async () => await DL1.exists("board-direct-lookup"), 5000, "Context view displays Direct lookup setting");
    // Add & share a tiny file, fetch from DL2 -> proves custom UDP lookup server is actually queried!
    await DL1.click("view-map");
    await DL1.click("new-thread");
    await DL1.type("in-title", "Lookup check");
    await DL1.type("in-goal", "Verify custom lookup server");
    await DL1.click("dlg-add");
    dl1 = await DL1.until((s) => s.cards.length === 1 && s.selected, 10000, "DL1 card created");
    const dlFile = path.join(tmp, "dl-check.txt");
    writeFileSync(dlFile, "DIRECT_CUSTOM_LOOKUP_PAYLOAD");
    const dlAdd = await DL1.cmd(`add-file ${dlFile}`);
    await DL1.until((s) => s.contexts.some((c) => c.id === dlAdd.id), 10000, "DL1 file added");
    await DL1.until((s) => s.contexts.find((c) => c.id === dlAdd.id)?.shared === true, 10000, "DL1 file shared");

    const DL2 = new App("DL2", dataDL2, { COLLABCORE_ROOM_URL: roomUrl, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
    apps.push(DL2);
    DL2.start();
    await DL2.until((s) => s.screen === "name", 20000, "DL2 name");
    await DL2.type("in-name", "Omar");
    await DL2.click("continue");
    await DL2.until((s) => s.screen === "pick", 5000, "DL2 pick");
    await DL2.type("in-link", dl1.shareLink);
    await DL2.click("join-board");
    await DL2.until((s) => s.screen === "board" && s.live, 20000, "DL2 joined");
    await DL2.click(`rail-${dl1.cards[0].id}`);
    const dl2 = await DL2.until((s) => s.contexts.find((c) => c.id === dlAdd.id)?.fetchState === "ready", 20000, "DL2 fetched via custom lookup");
    check(
      stunSrv.hits() >= 1 && dl2.lastDirectTransfer?.lookupServer === stunSrv.addr && dl2.lastDirectTransfer?.stunSucceeded === true,
      `Part C: custom Direct lookup server queried (${stunSrv.hits()} UDP hit(s)) and succeeded`,
    );
    await DL1.stop();
    await DL2.stop();

    // Direct lookup "None, same network only": zero outside lookup calls!
    const hitsBeforeNone = stunSrv.hits();
    const dataDLNone = path.join(tmp, "dl-none");
    extraDirs.push(dataDLNone);
    const DLNone = new App("DLNone", dataDLNone, { COLLABCORE_ROOM_URL: roomUrl, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
    apps.push(DLNone);
    DLNone.start();
    await DLNone.until((s) => s.screen === "name", 20000, "DLNone name");
    await DLNone.type("in-name", "Pat");
    await DLNone.click("continue");
    await DLNone.until((s) => s.screen === "pick", 5000, "DLNone pick");
    await DLNone.type("in-board", "Same Network Board");
    await DLNone.click("sharing-opt-direct");
    await DLNone.click("direct-lookup-opt-none");
    await DLNone.click("create-board");
    const dln = await DLNone.until((s) => s.screen === "board" && s.live, 20000, "DLNone board created");
    check(dln.directLookup?.kind === "none" && stunSrv.hits() === hitsBeforeNone, "Part C: Direct 'None, same network only' stored cleanly with zero lookup calls");
    await DLNone.stop();

    // 8b. Part B1 & B3: Mid-session drop, offline state UI + screenshot, queued offline edits (no loss/duplication), and sleep/wake proxy pause
    const proxyResil = await startCtrlProxy(roomPort);
    const dataPA = path.join(tmp, "pa");
    const dataPB = path.join(tmp, "pb");
    extraDirs.push(dataPA, dataPB);
    const PA = new App("PA", dataPA, { COLLABCORE_ROOM_URL: proxyResil.url, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
    apps.push(PA);
    PA.start();
    await PA.until((s) => s.screen === "name", 20000, "PA name");
    await PA.type("in-name", "Quinn");
    await PA.click("continue");
    await PA.until((s) => s.screen === "pick", 5000, "PA pick");
    await PA.type("in-board", "Resilience Board");
    await PA.click("sharing-opt-none");
    await PA.click("create-board");
    let pa = await PA.until((s) => s.screen === "board" && s.live, 20000, "PA board live");

    const PB = new App("PB", dataPB, { COLLABCORE_ROOM_URL: roomUrl, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
    apps.push(PB);
    PB.start();
    await PB.until((s) => s.screen === "name", 20000, "PB name");
    await PB.type("in-name", "Riley");
    await PB.click("continue");
    await PB.until((s) => s.screen === "pick", 5000, "PB pick");
    await PB.type("in-link", pa.shareLink.replace(proxyResil.url, roomUrl));
    await PB.click("join-board");
    await PB.until((s) => s.screen === "board" && s.live, 20000, "PB joined");

    // Cut the proxy mid-session
    proxyResil.setDropNew(true);
    proxyResil.killActive();
    pa = await PA.until((s) => s.screen === "board" && !s.live, 10000, "PA detects mid-session drop");
    const b1 = [await PA.cmd("bounds offline-banner"), await PA.cmd("bounds rail-status")];
    check(b1.every((r) => r.ok), `B1: offline state shows shape + word banner and rail status (${JSON.stringify(b1)} view ${pa.view})`);
    // Create a card while offline -> queued locally, never lost, never duplicated on return!
    await PA.click("view-map");
    await PA.click("new-thread");
    await PA.type("in-title", "Typed while offline");
    await PA.type("in-goal", "Must sync once on return");
    await PA.click("dlg-add");
    pa = await PA.until((s) => s.pendingOps >= 1 && s.cards.some((c) => c.title === "Typed while offline"), 5000, "PA queued offline card");
    await PA.prodSnap("offline-state.png");
    // Restore proxy -> reconnects, drains queue, PB receives card exactly once, PA has it exactly once
    proxyResil.setDropNew(false);
    pa = await PA.until((s) => s.live && s.pendingOps === 0, 20000, "PA reconnected and flushed offline queue");
    const pbAfterOffline = await PB.until((s) => s.cards.some((c) => c.title === "Typed while offline"), 10000, "PB received card typed while PA offline");
    check(
      pa.cards.filter((c) => c.title === "Typed while offline").length === 1 &&
        pbAfterOffline.cards.filter((c) => c.title === "Typed while offline").length === 1,
      "B1: edit typed while offline synced to peer with zero loss and zero duplication",
    );

    // B3: Simulate laptop sleep/wake by silently blackholing TCP packets for SLEEP_PAUSE_MS (> 25s ping+pong timeout)
    proxyResil.setPaused(true);
    pa = await PA.until((s) => !s.live, SLEEP_PAUSE_MS + 10000, "PA detected half-open blackhole via keepalive");
    const remainingSleep = SLEEP_PAUSE_MS - 26000;
    if (remainingSleep > 0) await sleep(remainingSleep);
    proxyResil.killActive();
    proxyResil.setPaused(false);
    pa = await PA.until((s) => s.live, 35000, "PA recovered automatically after sleep/wake proxy pause");
    await PB.click("view-map");
    await PB.click("new-thread");
    await PB.type("in-title", "Post-wake sync");
    await PB.type("in-goal", "Confirm live after wake");
    await PB.click("dlg-add");
    pa = await PA.until((s) => s.cards.some((c) => c.title === "Post-wake sync"), 10000, "PA synced after wake");
    check(pa.live && pa.cards.some((c) => c.title === "Post-wake sync"), `B3: connection recovered on its own after ${SLEEP_PAUSE_MS}ms blackhole pause`);

    // B4a: Idle CPU with board open (5s sample)
    const c0 = cpuSecs(PA.proc.pid);
    const t0 = Date.now();
    await sleep(5000);
    const c1 = cpuSecs(PA.proc.pid);
    const idleCpuPct = ((c1 - c0) / ((Date.now() - t0) / 1000)) * 100;
    check(idleCpuPct < 3.0, `B4: idle board CPU stays low (${idleCpuPct.toFixed(2)}%)`);
    await PA.stop();
    await PB.stop();

    // B4b: Fragmented & delayed TCP proxy (3-byte chunks with 8ms delays)
    const proxyFrag = await startCtrlProxy(roomPort, { fragment: true });
    const dataFrag = path.join(tmp, "frag");
    extraDirs.push(dataFrag);
    mkdirSync(dataFrag, { recursive: true });
    const paRooms = JSON.parse(readFileSync(path.join(dataPA, "rooms.json"), "utf8"));
    paRooms.rooms[0].service = proxyFrag.url;
    writeFileSync(path.join(dataFrag, "identity.json"), readFileSync(path.join(dataPA, "identity.json")));
    copyFileSync(path.join(dataPA, "member-secret"), path.join(dataFrag, "member-secret"));
    writeFileSync(path.join(dataFrag, "rooms.json"), JSON.stringify(paRooms));
    const Frag = new App("Frag", dataFrag, { COLLABCORE_ROOM_URL: proxyFrag.url, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
    apps.push(Frag);
    Frag.start();
    const fragState = await Frag.until((s) => s.screen === "board" && s.live && s.cards.some((c) => c.title === "Post-wake sync"), 20000, "Frag received snapshot over fragmented delayed TCP");
    check(fragState.live && fragState.cards.length >= 2, "B4: room::pump handles fragmented delayed frames cleanly without stalling");
    await Frag.stop();

    // B2: App starts with unreachable room -> no hang, no blank window, plain message, saved boards still listed & switchable
    const dataUnreach = path.join(tmp, "unreach");
    extraDirs.push(dataUnreach);
    mkdirSync(dataUnreach, { recursive: true });
    const reachRoom = { ...paRooms.rooms[0], service: roomUrl };
    const deadRoom = { id: "dead-room-1", secret: reachRoom.secret, name: "Unreachable Board", service: `http://127.0.0.1:${deadT3}` };
    writeFileSync(path.join(dataUnreach, "identity.json"), readFileSync(path.join(dataPA, "identity.json")));
    copyFileSync(path.join(dataPA, "member-secret"), path.join(dataUnreach, "member-secret"));
    writeFileSync(path.join(dataUnreach, "rooms.json"), JSON.stringify({ current: deadRoom.id, rooms: [deadRoom, reachRoom] }));
    const Unreach = new App("Unreach", dataUnreach, { COLLABCORE_ROOM_URL: `http://127.0.0.1:${deadT3}`, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
    apps.push(Unreach);
    Unreach.start();
    const uState = await Unreach.until((s) => s.roomError && s.savedRooms?.length === 2, 15000, "Unreach shows plain offline message and lists saved boards");
    check(
      (await Unreach.exists("room-unreachable-card")) && (await Unreach.exists("saved-boards-list")) && uState.savedRooms.length === 2,
      "B2: unreachable startup shows plain offline card and lists all saved boards",
    );
    await Unreach.click(`saved-board-${reachRoom.id}`);
    const switched = await Unreach.until((s) => s.screen === "board" && s.live, 15000, "Switched from unreachable board to working saved board");
    check(switched.live, "B2: clicking a reachable saved board opens it immediately");
    await Unreach.stop();

    // B5: Corrupt / half-written rooms.json -> recovers undamaged board, 0o600 permissions, doesn't brick
    const dataCorrupt = path.join(tmp, "corrupt");
    extraDirs.push(dataCorrupt);
    mkdirSync(dataCorrupt, { recursive: true });
    writeFileSync(path.join(dataCorrupt, "identity.json"), readFileSync(path.join(dataPA, "identity.json")));
    copyFileSync(path.join(dataPA, "member-secret"), path.join(dataCorrupt, "member-secret"));
    writeFileSync(
      path.join(dataCorrupt, "rooms.json"),
      `{"current":"${reachRoom.id}","rooms":[${JSON.stringify(reachRoom)},{"id":"half-written","name":"Trunc`,
    );
    const Corrupt = new App("Corrupt", dataCorrupt, { COLLABCORE_ROOM_URL: roomUrl, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
    apps.push(Corrupt);
    Corrupt.start();
    const cState = await Corrupt.until((s) => s.screen === "board" && s.live && s.savedRooms?.length === 1, 15000, "Corrupt rooms.json recovered intact board");
    const recoveredMode = statSync(path.join(dataCorrupt, "rooms.json")).mode & 0o777;
    check(
      cState.live && cState.savedRooms.length === 1 && recoveredMode === 0o600,
      `B5: half-written rooms.json recovered intact board and rewrote atomically with mode 0o${recoveredMode.toString(8)}`,
    );
    await Corrupt.stop();

    // B6: Slow, failing, and huge (6 MB > 4 MiB cap) Notion fetches + halfway-aborted R2 upload never block main thread
    let slowMcpMode = "slow";
    const slowMcpPort = await freePort();
    const slowMcp = http.createServer((req, res) => {
      const chunks = [];
      req.on("data", (c) => chunks.push(c));
      req.on("end", async () => {
        if (req.url !== "/mcp") {
          res.writeHead(404);
          return res.end();
        }
        let body = {};
        try { body = JSON.parse(Buffer.concat(chunks).toString()); } catch {}
        const id = body.id ?? 1;
        if (body.method === "initialize") {
          res.writeHead(200, { "content-type": "application/json", "mcp-session-id": "sm1" });
          return res.end(JSON.stringify({ jsonrpc: "2.0", id, result: { protocolVersion: "2025-06-18", capabilities: { tools: {} }, serverInfo: { name: "sm", version: "1" } } }));
        }
        if (body.method === "notifications/initialized") {
          res.writeHead(202);
          return res.end();
        }
        if (body.method === "tools/list") {
          res.writeHead(200, { "content-type": "application/json" });
          return res.end(JSON.stringify({ jsonrpc: "2.0", id, result: { tools: [{ name: "notion-fetch" }] } }));
        }
        if (body.method === "tools/call") {
          if (slowMcpMode === "slow") {
            await sleep(1500);
            res.writeHead(200, { "content-type": "application/json" });
            return res.end(JSON.stringify({ jsonrpc: "2.0", id, result: { content: [{ type: "text", text: JSON.stringify({ title: "Slow Page", text: "Arrived off main thread" }) }] } }));
          }
          if (slowMcpMode === "huge") {
            res.writeHead(200, { "content-type": "application/json" });
            return res.end(JSON.stringify({ jsonrpc: "2.0", id, result: { content: [{ type: "text", text: JSON.stringify({ title: "Huge Page", text: "X".repeat(6 * 1024 * 1024) }) }] } }));
          }
          res.writeHead(500);
          return res.end("upstream error");
        }
        res.writeHead(404);
        res.end();
      });
    });
    await new Promise((r) => slowMcp.listen(slowMcpPort, "127.0.0.1", r));
    prodCleanups.push(() => new Promise((r) => slowMcp.close(() => r())));

    const abortProxy = await startCtrlProxy(roomPort);
    const dataB6 = path.join(tmp, "b6");
    extraDirs.push(dataB6);
    const B6 = new App("B6", dataB6, {
      COLLABCORE_ROOM_URL: abortProxy.url,
      COLLABCORE_MCP_NOTION_URL: `http://127.0.0.1:${slowMcpPort}/mcp`,
      T3_ORIGIN: `http://127.0.0.1:${deadT3}`,
    });
    mkdirSync(dataB6, { recursive: true });
    writeFileSync(
      path.join(dataB6, "context-auth.json"),
      JSON.stringify({
        notion: {
          endpoint: `http://127.0.0.1:${slowMcpPort}/mcp`,
          resource: `http://127.0.0.1:${slowMcpPort}/mcp`,
          token_endpoint: `http://127.0.0.1:${slowMcpPort}/token`,
          tokens: { access_token: "tok" },
        },
      }),
    );
    apps.push(B6);
    B6.start();
    await B6.until((s) => s.screen === "name", 20000, "B6 name");
    await B6.type("in-name", "Sam");
    await B6.click("continue");
    await B6.until((s) => s.screen === "pick", 5000, "B6 pick");
    await B6.type("in-board", "Main Thread Board");
    await B6.click("sharing-opt-stored");
    await B6.click("create-board");
    await B6.until((s) => s.screen === "board" && s.live, 20000, "B6 board");
    await B6.click("view-context");
    const sampleMainThread = async (samples = 8) => {
      let maxMs = 0;
      for (let i = 0; i < samples; i++) {
        const t = Date.now();
        await B6.state();
        maxMs = Math.max(maxMs, Date.now() - t);
        await sleep(120);
      }
      return maxMs;
    };
    let worstLatency = 0;
    for (const [m, url] of [
      ["slow", "https://www.notion.so/slow-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"],
      ["huge", "https://www.notion.so/huge-bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"],
      ["fail", "https://www.notion.so/fail-cccccccccccccccccccccccccccccccc"],
    ]) {
      slowMcpMode = m;
      await B6.click("board-ctx-add");
      await B6.click("ctx-menu-link");
      await B6.until((s) => s.contextForm?.source === "link", 5000, `B6 link form (${m})`);
      await B6.type("in-context-url", url);
      await B6.click("ctx-form-submit");
      worstLatency = Math.max(worstLatency, await sampleMainThread(10));
      await B6.until((s) => !s.contextForm?.resolving, 10000, `B6 resolve done (${m})`);
      if ((await B6.state()).contextForm) {
        await B6.click("ctx-form-cancel");
        await B6.until((s) => !s.contextForm, 5000, `B6 form closed (${m})`);
      }
    }
    // Aborted R2 share halfway: add a thread + file, enable abortContentMidway, click Share -> UI stays responsive & shows clean error
    await B6.click("view-map");
    await B6.click("new-thread");
    await B6.type("in-title", "Abort share");
    await B6.type("in-goal", "Mid-upload fail");
    await B6.click("dlg-add");
    await B6.until((s) => s.cards.length === 1 && s.selected, 10000, "B6 card");
    const abortFile = path.join(tmp, "abort-upload.bin");
    writeFileSync(abortFile, randomBytes(8192));
    const abortAdd = await B6.cmd(`add-file ${abortFile}`);
    await B6.until((s) => s.contexts.some((c) => c.id === abortAdd.id), 10000, "B6 file added");
    abortProxy.setAbortContentMidway(true);
    await B6.click(`ctx-share-${abortAdd.id}`);
    worstLatency = Math.max(worstLatency, await sampleMainThread(6));
    const b6AfterAbort = await B6.until((s) => s.toast !== null, 10000, "B6 showed clean toast on halfway upload failure");
    check(
      worstLatency < 150 && b6AfterAbort.contexts.find((c) => c.id === abortAdd.id)?.shared !== true,
      `B6: slow/huge/failing Notion & aborted R2 share never froze main thread (max=${worstLatency}ms)`,
    );
    await B6.stop();

    // A5: Protocol version refusal UI ("Update CollabCore to open this board.") + screenshot
    const v99Port = await freePort();
    const v99Persist = path.join(tmp, "room-v99");
    const v99Wrangler = spawn(
      path.join(ROOT, "node_modules/.bin/wrangler"),
      [
        "dev",
        "--config",
        path.join(ROOT, "service/wrangler.selfhost.jsonc"),
        "--ip",
        "127.0.0.1",
        "--port",
        String(v99Port),
        "--persist-to",
        v99Persist,
        "--var",
        "MIN_PROTOCOL_VERSION:99",
        "--show-interactive-dev-session=false",
      ],
      { cwd: ROOT, detached: true, stdio: "ignore", env: { ...process.env, CI: "1", WRANGLER_SEND_METRICS: "false" } },
    );
    prodCleanups.push(() => {
      try { process.kill(-v99Wrangler.pid, "SIGTERM"); } catch {}
    });
    await waitFor(
      async () => {
        try {
          return (await fetch(`http://127.0.0.1:${v99Port}/health`)).ok;
        } catch {
          return false;
        }
      },
      30000,
      "v99 wrangler health",
    );
    const v99Room = await (await fetch(`http://127.0.0.1:${v99Port}/rooms`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ name: "Future Board" }),
    })).json();
    const dataV99 = path.join(tmp, "v99");
    extraDirs.push(dataV99);
    mkdirSync(dataV99, { recursive: true });
    writeFileSync(path.join(dataV99, "identity.json"), readFileSync(path.join(dataPA, "identity.json")));
    copyFileSync(path.join(dataPA, "member-secret"), path.join(dataV99, "member-secret"));
    writeFileSync(
      path.join(dataV99, "rooms.json"),
      JSON.stringify({
        current: v99Room.id,
        rooms: [{ id: v99Room.id, secret: v99Room.secret, name: v99Room.name, service: `http://127.0.0.1:${v99Port}` }],
      }),
    );
    const V99 = new App("V99", dataV99, { COLLABCORE_ROOM_URL: `http://127.0.0.1:${v99Port}`, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
    apps.push(V99);
    V99.start();
    const v99State = await V99.until((s) => s.updateRequired === true, 15000, "V99 shows update required refusal");
    check(
      v99State.updateRequired && (await V99.exists("update-required-card")) && (await V99.exists("update-required-msg")),
      'A5: protocol too old shows "Update CollabCore to open this board."',
    );
    await V99.prodSnap("update-required.png");
    await V99.click("back-to-boards");
    await V99.until((s) => s.screen === "pick", 5000, "V99 back-to-boards returns to board picker");
    await V99.stop();

    // A6: Pre-registered confidential OAuth client (no DCR) + Worker POST /oauth/token exchange & refresh
    const GH_TEST_CID = "fake_gh_client_id";
    const GH_TEST_SECRET = "fake_gh_secret_e2e_only";
    const fakeGhMcp = await startFakeMcpServer({
      mode: "github",
      disableDcr: true,
      preRegisteredClient: {
        client_id: GH_TEST_CID,
        client_secret: GH_TEST_SECRET,
        allowLoopbackAnyPort: true,
      },
    });
    prodCleanups.push(() => fakeGhMcp.close());
    const oauthPort = await freePort();
    const oauthUrl = `http://127.0.0.1:${oauthPort}`;
    const oauthPersist = path.join(tmp, "room-oauth");
    const oauthLogPath = path.join(tmp, "oauth-wrangler.log");
    const oauthWrangler = spawn(
      path.join(ROOT, "node_modules/.bin/wrangler"),
      [
        "dev",
        "--config",
        path.join(ROOT, "service/wrangler.selfhost.jsonc"),
        "--ip",
        "127.0.0.1",
        "--port",
        String(oauthPort),
        "--persist-to",
        oauthPersist,
        "--var",
        `OAUTH_GITHUB_CLIENT_ID:${GH_TEST_CID}`,
        "--var",
        `OAUTH_GITHUB_CLIENT_SECRET:${GH_TEST_SECRET}`,
        "--var",
        `OAUTH_GITHUB_TOKEN_URL:${fakeGhMcp.origin}/token`,
        "--show-interactive-dev-session=false",
      ],
      {
        cwd: ROOT,
        detached: true,
        stdio: ["ignore", openSync(oauthLogPath, "a"), openSync(oauthLogPath, "a")],
        env: { ...process.env, CI: "1", WRANGLER_SEND_METRICS: "false" },
      },
    );
    prodCleanups.push(() => {
      try { process.kill(-oauthWrangler.pid, "SIGTERM"); } catch {}
    });
    await waitFor(
      async () => {
        try {
          return (await fetch(`${oauthUrl}/health`)).ok;
        } catch {
          return false;
        }
      },
      30000,
      "oauth wrangler health",
    );

    // Worker /oauth/token negative security checks
    const badSourceRes = await fetch(`${oauthUrl}/oauth/token`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ source: "evil", grant_type: "refresh_token", client_id: GH_TEST_CID, refresh_token: "x" }),
    });
    const badCidRes = await fetch(`${oauthUrl}/oauth/token`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ source: "github", grant_type: "refresh_token", client_id: "wrong_cid", refresh_token: "x" }),
    });
    const badRedirectRes = await fetch(`${oauthUrl}/oauth/token`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        source: "github",
        grant_type: "authorization_code",
        client_id: GH_TEST_CID,
        code: "abc",
        redirect_uri: "https://evil.example/callback",
        code_verifier: "a".repeat(43),
      }),
    });
    const unconfiguredRes = await fetch(`${oauthUrl}/oauth/token`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ source: "google-drive", grant_type: "refresh_token", client_id: "any", refresh_token: "x" }),
    });
    check(
      badSourceRes.status === 400 &&
        badCidRes.status === 403 &&
        badRedirectRes.status === 400 &&
        unconfiguredRes.status === 503,
      `A6: Worker /oauth/token rejects bad source (${badSourceRes.status}), mismatched client_id (${badCidRes.status}), non-loopback redirect (${badRedirectRes.status}), and unconfigured provider (${unconfiguredRes.status})`,
    );

    const oauthRoom = await (await fetch(`${oauthUrl}/rooms`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ name: "Pre-reg OAuth Board" }),
    })).json();
    const dataGh = path.join(tmp, "gh-prereg");
    extraDirs.push(dataGh);
    mkdirSync(dataGh, { recursive: true });
    writeFileSync(path.join(dataGh, "identity.json"), readFileSync(path.join(dataPA, "identity.json")));
    copyFileSync(path.join(dataPA, "member-secret"), path.join(dataGh, "member-secret"));
    writeFileSync(
      path.join(dataGh, "rooms.json"),
      JSON.stringify({
        current: oauthRoom.id,
        rooms: [{ id: oauthRoom.id, secret: oauthRoom.secret, name: oauthRoom.name, service: oauthUrl }],
      }),
    );
    const GH = new App("GH", dataGh, {
      COLLABCORE_ROOM_URL: oauthUrl,
      COLLABCORE_MCP_GITHUB_URL: fakeGhMcp.url,
      COLLABCORE_MCP_GITHUB_CLIENT_ID: GH_TEST_CID,
      T3_ORIGIN: `http://127.0.0.1:${deadT3}`,
    });
    apps.push(GH);
    GH.start();
    await GH.until((s) => s.screen === "board" && s.live, 20000, "GH board open");
    await GH.click("view-context");
    await GH.click("board-ctx-add");
    await GH.click("ctx-menu-github");
    await GH.until(
      (s) =>
        s.sourceConnect?.source === "github" &&
        s.sourceConnect?.stage === "signing-in" &&
        s.webview?.shown &&
        s.webview.current?.startsWith(`${fakeGhMcp.origin}/authorize`),
      20000,
      "GH: pre-registered GitHub OAuth sign-in page loaded in WKWebView",
    );
    await GH.webClick("Approve access", false, "source-connect-view");
    let ghState = await GH.until(
      (s) =>
        s.connectedSources?.includes("github") &&
        s.contextPicker?.source === "github" &&
        !s.contextPicker.loading &&
        s.contextPicker.hits.length >= 1,
      20000,
      "GH: connected via Worker /oauth/token and picker populated",
    );
    const ghAuthPath = path.join(dataGh, "context-auth.json");
    const ghAuthRaw = readFileSync(ghAuthPath, "utf8");
    const ghAuthMode = statSync(ghAuthPath).mode & 0o777;
    check(
      ghAuthMode === 0o600 &&
        fakeGhMcp.control.stats.registrations === 0 &&
        fakeGhMcp.control.stats.authorizations === 1 &&
        fakeGhMcp.control.stats.tokenExchanges === 1 &&
        !ghAuthRaw.includes(GH_TEST_SECRET),
      "A6: pre-registered client skipped DCR, exchanged code via Worker /oauth/token with server-side secret, and kept secret off disk",
    );

    await GH.click("ctx-pick-0");
    ghState = await GH.until(
      (s) => s.contexts.some((c) => c.title === "Pre-registered MCP issue" && c.via === "mcp"),
      15000,
      "GH: picked GitHub issue added",
    );
    const ghCtx = ghState.contexts.find((c) => c.title === "Pre-registered MCP issue");
    const ghCacheFile = path.join(dataGh, "context-cache", `${ghCtx.id}.md`);
    check(
      ghCtx.source === "GitHub" &&
        ghCtx.via === "mcp" &&
        existsSync(ghCacheFile) &&
        readFileSync(ghCacheFile, "utf8").includes("GH_BODY_V1"),
      "A6: pre-registered GitHub adapter fetched and cached issue body",
    );

    // Expire access token so Refresh must call Worker POST /oauth/token (grant_type=refresh_token)
    fakeGhMcp.control.expireAccessTokens();
    fakeGhMcp.control.bumpVersion();
    await GH.click(`ctx-refresh-${ghCtx.id}`);
    await GH.until(
      (s) => s.contexts.find((c) => c.id === ghCtx.id)?.title === "Pre-registered MCP issue (v2)",
      15000,
      "GH: refreshed GitHub item after access token expiry via Worker refresh_token proxy",
    );
    const oauthLogs = existsSync(oauthLogPath) ? readFileSync(oauthLogPath, "utf8") : "";
    check(
      fakeGhMcp.control.stats.tokenRefreshes >= 1 &&
        readFileSync(ghCacheFile, "utf8").includes("GH_BODY_V2") &&
        !oauthLogs.includes(GH_TEST_SECRET),
      "A6: token refresh succeeded via Worker /oauth/token and Worker logs never leaked client secret",
    );
    await GH.stop();

    // A7: Open-source hosted model: GitHub sign-in, verified identity, invite join without sign-in,
    // free allowance limit notice, real idle expiry warning + keep-active, and "Use our own room" self-host switch.
    console.log("scenario A7: hosted sign-in, free allowance, idle warning, and self-host switch");
    const ossGhCodes = new Map();
    const ossGhUser = { id: 20042, login: "ava-oss", name: "Ava Chen" };
    const ossFakeGh = http.createServer(async (req, res) => {
      const u = new URL(req.url, "http://127.0.0.1");
      if (u.pathname === "/login/oauth/authorize" && req.method === "GET") {
        const redirectUri = u.searchParams.get("redirect_uri") ?? "";
        const state = u.searchParams.get("state") ?? "";
        const approveUrl = `/login/oauth/approve?redirect_uri=${encodeURIComponent(redirectUri)}&state=${encodeURIComponent(state)}`;
        const html = `<!doctype html><html><body style="background:#15171c;color:#eceae4;font-family:-apple-system,sans-serif;padding:40px">
          <h2>Authorize CollabCore</h2>
          <p>Sign in as <strong>${ossGhUser.name}</strong> (@${ossGhUser.login})</p>
          <p>Scope: read:user</p>
          <button type="button" onclick="window.location.href='${approveUrl}'" style="padding:10px 18px;font-size:14px;cursor:pointer">Authorize CollabCore</button>
        </body></html>`;
        res.writeHead(200, { "Content-Type": "text/html; charset=utf-8" });
        res.end(html);
        return;
      }
      if (u.pathname === "/login/oauth/approve" && req.method === "GET") {
        const cb = new URL(u.searchParams.get("redirect_uri"));
        const code = `oss_gh_code_${randomBytes(8).toString("hex")}`;
        ossGhCodes.set(code, ossGhUser);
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
        const user = ossGhCodes.get(code);
        if (!user) {
          res.writeHead(400, { "Content-Type": "application/json" });
          res.end(JSON.stringify({ error: "bad_code" }));
          return;
        }
        ossGhCodes.delete(code);
        const tok = `gho_oss_${code}`;
        ossGhCodes.set(tok, user);
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ access_token: tok, token_type: "bearer", scope: "read:user" }));
        return;
      }
      if (u.pathname === "/user" && req.method === "GET") {
        const tok = (req.headers.authorization ?? "").replace(/^Bearer\s+/, "");
        const user = ossGhCodes.get(tok);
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
    await new Promise((r) => ossFakeGh.listen(0, "127.0.0.1", r));
    prodCleanups.push(() => new Promise((r) => ossFakeGh.close(r)));
    const ossGhOrigin = `http://127.0.0.1:${ossFakeGh.address().port}`;

    const hostedPort = await freePort();
    const hostedUrl = `http://127.0.0.1:${hostedPort}`;
    const hostedPersist = path.join(tmp, "room-hosted");
    const hostedWrangler = spawn(
      path.join(ROOT, "node_modules/.bin/wrangler"),
      [
        "dev",
        "--config",
        path.join(ROOT, "service/wrangler.jsonc"),
        "--ip",
        "127.0.0.1",
        "--port",
        String(hostedPort),
        "--persist-to",
        hostedPersist,
        "--var",
        "AUTH_GITHUB_CLIENT_ID:oss_gh_cid",
        "--var",
        "AUTH_GITHUB_CLIENT_SECRET:oss_gh_secret_e2e",
        "--var",
        "AUTH_SESSION_SECRET:oss_session_secret_0123456789abcdef",
        "--var",
        `AUTH_GITHUB_AUTHORIZE_URL:${ossGhOrigin}/login/oauth/authorize`,
        "--var",
        `AUTH_GITHUB_TOKEN_URL:${ossGhOrigin}/login/oauth/access_token`,
        "--var",
        `AUTH_GITHUB_USER_URL:${ossGhOrigin}/user`,
        "--var",
        "LIMIT_FREE_STORED_BOARDS:1",
        "--var",
        "STORED_MODE_ENABLED:true",
        "--var",
        "LIMIT_FREE_DIRECT_BOARDS:5",
        "--var",
        "LIMIT_FREE_STORAGE_BYTES:262144000",
        "--var",
        "IDLE_WARN_SECONDS:3",
        "--var",
        "IDLE_EXPIRE_SECONDS:45",
        "--show-interactive-dev-session=false",
      ],
      { cwd: ROOT, detached: true, stdio: "ignore", env: { ...process.env, CI: "1", WRANGLER_SEND_METRICS: "false" } },
    );
    prodCleanups.push(() => {
      try { process.kill(-hostedWrangler.pid, "SIGTERM"); } catch {}
    });

    const selfHostPort = await freePort();
    const selfHostUrl = `http://127.0.0.1:${selfHostPort}`;
    const selfHostPersist = path.join(tmp, "room-selfhost");
    const selfHostWrangler = spawn(
      path.join(ROOT, "node_modules/.bin/wrangler"),
      [
        "dev",
        "--config",
        path.join(ROOT, "service/wrangler.selfhost.jsonc"),
        "--ip",
        "127.0.0.1",
        "--port",
        String(selfHostPort),
        "--persist-to",
        selfHostPersist,
        "--var",
        "STORED_MODE_ENABLED:true",
        "--show-interactive-dev-session=false",
      ],
      { cwd: ROOT, detached: true, stdio: "ignore", env: { ...process.env, CI: "1", WRANGLER_SEND_METRICS: "false" } },
    );
    prodCleanups.push(() => {
      try { process.kill(-selfHostWrangler.pid, "SIGTERM"); } catch {}
    });

    await waitFor(() => fetch(`${hostedUrl}/health`).then((r) => r.ok, () => false), 30000, "hosted wrangler health");
    await waitFor(() => fetch(`${selfHostUrl}/health`).then((r) => r.ok, () => false), 30000, "self-host wrangler health");

    // 1. Anonymous create is refused by the hosted room.
    const anonCreateRes = await fetch(`${hostedUrl}/rooms`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ name: "Anon attempt" }),
    });
    check(anonCreateRes.status === 401, `A7: hosted room refuses anonymous POST /rooms (${anonCreateRes.status})`);

    // 2. First-launch sign-in -> board creation (timed!)
    const dataOssA = path.join(tmp, "oss-a");
    const dataOssB = path.join(tmp, "oss-b");
    extraDirs.push(dataOssA, dataOssB);
    mkdirSync(dataOssA, { recursive: true });
    mkdirSync(dataOssB, { recursive: true });

    const launchT0 = Date.now();
    const OSS_A = new App("OSS_A", dataOssA, { COLLABCORE_ROOM_URL: hostedUrl, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
    apps.push(OSS_A);
    OSS_A.start();

    await OSS_A.until(
      (s) => s.screen === "name" && s.serviceConfig?.authRequired === true && s.signedIn === false,
      20000,
      "OSS_A hosted sign-in welcome screen",
    );
    check(
      (await OSS_A.exists("welcome-signin-screen")) && (await OSS_A.exists("sign-in-btn")),
      "A7: hosted room shows GitHub sign-in step on first launch",
    );
    let shotOverheadMs = 0;
    const shotT0 = Date.now();
    await OSS_A.ossSnap("01-sign-in.png");
    shotOverheadMs += Date.now() - shotT0;

    await OSS_A.click("sign-in-btn");
    await OSS_A.until(
      (s) => s.roomSignIn === "signing-in" && s.webview?.shown && s.webview.current?.includes("/login/oauth/authorize"),
      20000,
      "OSS_A GitHub authorize page in WKWebView",
    );
    await OSS_A.webClick("Authorize CollabCore", false, "room-signin-view");
    let ossA = await OSS_A.until(
      (s) => s.signedIn === true && s.screen === "pick" && s.me?.name === "Ava Chen",
      20000,
      "OSS_A signed in and landed on pick screen with verified name",
    );
    const acctMode = statSync(path.join(dataOssA, "account.json")).mode & 0o777;
    check(
      acctMode === 0o600 && ossA.account?.login === "ava-oss" && ossA.me?.name === "Ava Chen",
      `A7: signed-in session persisted 0o600 (${acctMode.toString(8)}) and verified name populated`,
    );

    await OSS_A.type("in-board", "OSS Hosted Board");
    await OSS_A.click("sharing-opt-stored");
    await OSS_A.until((s) => s.createSharingMode === "stored", 5000, "OSS_A selected stored mode");
    await OSS_A.click("create-board");
    ossA = await OSS_A.until((s) => s.screen === "board" && s.live, 20000, "OSS_A created stored board");
    const rawFirstBoardMs = Date.now() - launchT0;
    const netFirstBoardMs = Math.max(0, rawFirstBoardMs - shotOverheadMs);
    console.log(`  metric: first-launch-to-created-board (signed-in new user) = ${netFirstBoardMs} ms (raw with shot: ${rawFirstBoardMs} ms)`);
    const avaPerson = ossA.people.find((p) => p.name === "Ava Chen");
    check(
      ossA.board === "OSS Hosted Board" && avaPerson?.verified === true && avaPerson?.handle === "ava-oss",
      "A7: signed-in create works and board member identity comes from verified GitHub sign-in",
    );

    // 3. Unsigned teammate joins by invite link without signing in.
    const OSS_B = new App("OSS_B", dataOssB, { COLLABCORE_ROOM_URL: hostedUrl, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
    apps.push(OSS_B);
    OSS_B.start();
    await OSS_B.until((s) => s.screen === "name" && s.serviceConfig?.authRequired === true, 20000, "OSS_B welcome");
    await OSS_B.click("skip-to-join");
    await OSS_B.type("in-name", "Guest Ben");
    await OSS_B.click("continue");
    await OSS_B.until((s) => s.screen === "pick", 5000, "OSS_B pick");
    await OSS_B.type("in-link", ossA.shareLink);
    await OSS_B.click("join-board");
    const ossB = await OSS_B.until((s) => s.screen === "board" && s.live, 20000, "OSS_B joined hosted board by invite link");
    check(
      !ossB.signedIn &&
        ossB.people.some((p) => p.name === "Ava Chen" && p.verified === true) &&
        ossB.people.some((p) => p.name === "Guest Ben" && p.verified === false),
      "A7: invite joiner opens hosted board without signing in while creator identity is verified",
    );
    await OSS_B.stop();

    // 4. Real idle expiry warning banner appears on hosted board, and Keep active resets timer.
    ossA = await OSS_A.until((s) => s.boardExpiry?.warning === true, 12000, "OSS_A idle expiry warning banner");
    check(await OSS_A.exists("expiry-banner"), "A7: idle expiry warning banner shown in-app before expiry");
    await OSS_A.ossSnap("03-expiry-warning.png");
    await OSS_A.click("expiry-keep-active");
    ossA = await OSS_A.until((s) => s.boardExpiry?.warning === false, 10000, "OSS_A keep-active cleared warning");
    check(ossA.boardExpiry?.warning === false, "A7: Keep active resets idle timer and clears warning banner");

    // 5. Hitting free stored-board cap (1) shows plain limit message in the app.
    await OSS_A.click("switch-boards");
    await OSS_A.until((s) => s.screen === "pick", 5000, "OSS_A returned to pick screen");
    await OSS_A.type("in-board", "Second Stored Board");
    await OSS_A.click("sharing-opt-stored");
    await OSS_A.until((s) => s.createSharingMode === "stored", 5000, "OSS_A selected stored for 2nd board");
    await OSS_A.click("create-board");
    ossA = await OSS_A.until((s) => s.limitNotice?.code === "stored_board_limit_reached", 15000, "OSS_A limit notice");
    check(
      (await OSS_A.exists("limit-notice")) &&
        ossA.limitNotice.message.includes("free limit") &&
        !ossA.limitNotice.message.includes("—") &&
        !ossA.limitNotice.message.includes("–"),
      `A7: limit hit shows plain message without em/en dashes (${ossA.limitNotice?.message})`,
    );
    await OSS_A.ossSnap("02-limit-message.png");

    // 6. Switch to self-hosted room inside the app ("Use our own room"), sign-in off, persists across restart.
    await OSS_A.click("limit-use-own-room");
    await OSS_A.until((s) => s.roomSettingsOpen === true, 5000, "OSS_A room settings modal open");
    await OSS_A.click("room-opt-custom");
    await OSS_A.type("in-room-url", selfHostUrl);
    await OSS_A.ossSnap("04-use-own-room.png");
    await OSS_A.click("save-room-settings");
    ossA = await OSS_A.until(
      (s) => !s.roomSettingsOpen && s.customRoomUrl === selfHostUrl && s.serviceConfig?.authRequired === false,
      15000,
      "OSS_A switched to self-hosted room",
    );
    const settingsMode = statSync(path.join(dataOssA, "settings.json")).mode & 0o777;
    check(
      settingsMode === 0o600 && ossA.roomUrl === selfHostUrl && ossA.serviceConfig.limitsEnabled === false,
      `A7: in-app room setting saved 0o600 (${settingsMode.toString(8)}) and self-host reports auth/limits off`,
    );
    await OSS_A.type("in-board", "Team Self-Host Board");
    await OSS_A.click("sharing-opt-stored");
    await OSS_A.click("create-board");
    ossA = await OSS_A.until((s) => s.screen === "board" && s.live && s.board === "Team Self-Host Board", 20000, "OSS_A created board on self-host room");
    check(ossA.shareLink?.startsWith(selfHostUrl), "A7: self-hosted board created without sign-in on custom room");
    await OSS_A.stop();

    // Verify settings.json custom room URL persists across app restart (even when COLLABCORE_ROOM_URL points at hostedUrl).
    const OSS_A2 = new App("OSS_A2", dataOssA, { COLLABCORE_ROOM_URL: hostedUrl, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
    apps.push(OSS_A2);
    OSS_A2.start();
    const ossA2 = await OSS_A2.until((s) => s.screen === "board" && s.live && s.customRoomUrl === selfHostUrl, 20000, "OSS_A2 persisted custom room across restart");
    check(
      ossA2.roomUrl === selfHostUrl && ossA2.board === "Team Self-Host Board",
      "A7: custom room setting and saved self-host board persist across restart",
    );
    await OSS_A2.stop();
  } finally {
    for (const fn of prodCleanups.reverse()) await Promise.resolve(fn()).catch(() => {});
  }

  }

  // ---- Scenarios 9 to 11 (CollabCore phases 0, 1 and 5) share one new board: Lena (L) leads it and owns it, Wes (W) builds. ----
  // Shared by scenarios 9 to 12.
  const connectT3 = async (app) => {
    await app.until((s) => s.t3 === "needs-auth", 20000, "T3 Code not connected yet");
    await app.click("t3-connect");
    await app.until((s) => s.t3 === "awaiting-approval" && s.webview?.shown && s.webview.current?.startsWith(`${T3_ORIGIN}/connect-agent`), 30000, "approval page");
    await app.webClick("Supervised");
    await waitFor(async () => (await app.cmd("web-find Supervised")).checked, 10000, `${app.name}: Supervised chosen`);
    await app.webClick("Approve", true);
    return app.until((s) => s.t3 === "connected" && s.projects.includes("No project") && s.modelKeys.includes(MODEL), 30000, "connected with projects and models");
  };
  // A card through the app's own buttons: a root card from the map, a child from its parent's pane.
  const newCard = async (app, title, goal, { parent, assignee } = {}) => {
    if (parent) {
      await app.click(`rail-${parent}`);
      await app.until((s) => s.selected === parent, 5000, "parent selected");
      await app.click("new-child");
    } else {
      await app.click("view-map");
      if ((await app.state()).selected) await app.click("panel-close");
      await app.click("new-thread");
    }
    await app.type("in-title", title);
    await app.type("in-goal", goal);
    if (assignee) await app.click(`dlg-assign-${assignee}`);
    await app.click("dlg-add");
    const s = await app.until((s) => app.card(s, title) && s.selected === app.card(s, title).id, 10000, `card ${title} added`);
    return app.card(s, title).id;
  };


  if ([9, 10, 11].some(runs)) {
    const dataL = path.join(tmp, "lead");
    const dataW = path.join(tmp, "worker");
    extraDirs.push(dataL, dataW);
    const L = new App("L", dataL, { COLLABCORE_ROOM_URL: roomUrl });
    const W = new App("W", dataW, { COLLABCORE_ROOM_URL: roomUrl });
    apps.push(L, W);
    L.start();
    W.start();
    console.log("scenario 9-11 setup: lead board, board owner, board project");
    await L.until((s) => s.screen === "name", 20000, "first run");
    await L.type("in-name", "Lena");
    await L.click("continue");
    await L.until((s) => s.screen === "pick", 5000, "pick a board");
    await L.type("in-board", `Plan board ${TAG}`);
    await L.click("sharing-opt-none");
    await L.click("create-board");
    let l = await L.until((s) => s.screen === "board" && s.live, 20000, "board open");
    l = await connectT3(L);
    const lenaId = l.me.id;
    await L.click("share-link");
    const planLink = (await L.state()).clipboard;
    await W.until((s) => s.screen === "name", 20000, "first run");
    await W.type("in-name", "Wes");
    await W.click("continue");
    await W.until((s) => s.screen === "pick", 5000, "pick a board");
    await W.type("in-link", planLink);
    await W.click("join-board");
    let w = await W.until((s) => s.screen === "board" && s.live, 20000, "joined the plan board");
    w = await connectT3(W);
    const wesId = w.me.id;
    l = await L.until((s) => s.online.includes("Wes") && s.boardOwner === "Lena", 10000, "Wes online, Lena owns the board");
    w = await W.until((s) => s.boardOwner === "Lena", 10000, "W sees the board owner");
    check(l.boardOwner === "Lena" && w.boardOwner === "Lena" && (await L.exists(`board-owner-${lenaId}`)) && (await W.exists(`board-owner-${lenaId}`)), "phase 0: both apps show Lena, who made the board, as its owner");
    check(!(await W.exists("board-project-change")) && (await L.exists("board-project-change")), "phase 0: only the board owner gets Change on the board's project");
    await L.click("board-project-change");
    await L.click(`board-project-opt-${l.projects.indexOf("No project")}`);
    l = await L.until((s) => s.boardProject === "No project", 10000, "L: board project set");
    w = await W.until((s) => s.boardProject === "No project", 10000, "W: board project set");
    check(
      JSON.stringify(w.launchProjects) === '["No project"]' && w.chosenProject === "No project" && w.attachThreads <= w.threads,
      `phase 0: the board owner picks the board's T3 Code project; launch offers only it, attach lists ${w.attachThreads} of ${w.threads} threads`,
    );
    const { roomId: planRoom, secret: planSecret } = parseRoomLink(planLink);
    const rex = { id: randomUUID(), name: "Rex", color: "#8a8f98" };
    let mainThreadId = null;

    if (runs(9)) {
      console.log("scenario 9: phase 0, board owner and refusals");
      const wesCard = `Wes card ${TAG}`;
      const wesCardId = await newCard(W, wesCard, "Owned by Wes");
      const raw = await rawSession(roomPort, planRoom, planSecret, rex);
      raw.send({ op: "card.patch", id: wesCardId, patch: { facts: { run: "running", pendingRequests: 0, pullRequests: [], latest: { text: "forged", at: new Date().toISOString() }, seenAt: new Date().toISOString() } } });
      raw.send({ op: "card.del", id: wesCardId });
      const refusedPatch = await raw.refused("card.patch");
      const refusedDel = await raw.refused("card.del");
      check(refusedPatch.id === wesCardId && /creator or the assignee/.test(refusedPatch.reason), `phase 0: the room refuses a facts patch from Rex (not creator, assignee or owner): "${refusedPatch.reason}"`);
      check(refusedDel.id === wesCardId && /creator or the board owner/.test(refusedDel.reason), `phase 0: the room refuses a delete from Rex: "${refusedDel.reason}"`);
      raw.close();
      await sleep(500);
      l = await L.state();
      w = await W.state();
      check(
        [l, w].every((s) => L.card(s, wesCard)?.status === "Not started" && L.card(s, wesCard)?.latest == null),
        "phase 0: the card is unchanged in both apps after the refused ops",
      );
      await L.click(`rail-${wesCardId}`);
      await L.until((s) => s.selected === wesCardId, 5000, "L selected Wes's card");
      await L.click("delete-card");
      l = await L.until((s) => s.deleting === wesCardId, 5000, "delete waits for confirm");
      check(await L.exists("delete-confirm"), "phase 0: Delete asks to confirm first");
      await L.click("delete-confirm");
      await L.until((s) => !L.card(s, wesCard), 10000, "L: card deleted");
      await W.until((s) => !W.card(s, wesCard), 10000, "W: card deleted");
      check(true, "phase 0: the board owner deletes another member's card, and it leaves both apps");
    }

    if (runs(10)) {
      console.log("scenario 10: phase 1, assignee, spec, roll-up, report and inbox");
      const MAIN = `Checkout main ${TAG}`;
      const SPEC = "Prices come from the shared price table. Totals are in cents.";
      const mainId = await newCard(L, MAIN, "Ship the new checkout");
      await L.click("spec-edit");
      await L.type("in-spec", SPEC);
      await L.until((s) => s.selected === mainId, 2000, "main selected");
      await L.shot("phase01/spec-editor.png");
      await L.click("spec-save");
      l = await L.until((s) => L.card(s, MAIN)?.spec?.version === 1, 10000, "spec v1 saved");
      await W.until((s) => W.card(s, MAIN)?.spec?.version === 1 && W.card(s, MAIN).spec.text === SPEC, 10000, "W sees spec v1");
      check(L.card(l, MAIN).spec.text === SPEC, "phase 1: the creator writes the root card's shared spec, saved as v1 for everyone");
      const branches = [`Price table ${TAG}`, `Cart totals ${TAG}`, `Pay button ${TAG}`];
      const goals = ["Reply with the single word OK.", "Show cart totals in cents", "Add the pay button"];
      const ids = [];
      for (const [i, t] of branches.entries()) ids.push(await newCard(L, t, goals[i], { parent: mainId, assignee: wesId }));
      l = await L.state();
      check(branches.every((t) => L.card(l, t).assignee === "Wes" && L.card(l, t).driver === "Wes" && L.card(l, t).parentId === mainId), "phase 1: three branches under the main card, assigned to Wes in the new-thread dialog");
      w = await W.until((s) => s.forYou.find((g) => g.group === "Assigned to you")?.rows.length === 3, 10000, "W: three assigned rows");
      const assigned = w.forYou.find((g) => g.group === "Assigned to you");
      check(branches.every((t) => assigned.rows.some((r) => r.title === t && r.reason === "Lena assigned this to you")), 'phase 1: W sees the three branches under "Assigned to you"');
      await W.click("view-for-you");
      await W.shot("phase01/assigned-to-you.png");

      // W launches the first branch for real.
      await W.click(`fy-act-${ids[0]}`);
      await W.until((s) => s.selected === ids[0], 5000, "W selected the branch");
      check(await W.exists("board-project-fixed"), "phase 1: the launch form uses the board's project");
      await W.click("pick-model");
      await W.click(`model-opt-${w.modelKeys.indexOf(MODEL)}`);
      await W.click("launch");
      w = await W.until((s) => W.card(s, branches[0])?.threadId, 30000, "W: branch launched");
      const branchThread = W.card(w, branches[0]).threadId;
      extraThreadsToArchive.push({ dataDir: dataW, threadId: branchThread });
      const msg = w.lastLaunchMessage || "";
      check(msg.includes(`Goal: ${goals[0]}`) && msg.includes(`This is part of: ${MAIN}`) && msg.includes("Shared spec v1") && msg.includes(SPEC), "phase 1: the first message holds the branch goal, the ancestor and the root's spec v1");
      w = await W.until((s) => W.card(s, branches[0])?.status === "Idle" && W.card(s, branches[0])?.latest, 180000, "W: branch idle with a latest line");
      const latest = W.card(w, branches[0]).latest;
      l = await L.until((s) => L.card(s, branches[0])?.status === "Idle", 30000, "L sees the branch facts written by the driver");
      check(true, "phase 1: the bridge writes facts for the card Wes drives (Lena created it)");

      // W marks it done: the summary is prefilled from the agent's latest line.
      await W.click("mark-done");
      w = await W.until((s) => s.finishing === ids[0], 5000, "W: done asks for a summary");
      check(w.summaryDraft === latest, `phase 1: Mark done asks for a summary, prefilled with the agent's latest line ("${latest}")`);
      await W.click("done-confirm");
      w = await W.until((s) => W.card(s, branches[0])?.status === "Done", 10000, "W: branch done");
      check(W.card(w, branches[0]).summary === latest, "phase 1: the summary is stored in closed.summary");
      l = await L.until((s) => L.card(s, MAIN)?.rollup === "1 of 3 done" && L.card(s, MAIN).notices.length === 1, 10000, "L: roll-up and report");
      const report = L.card(l, MAIN).notices[0];
      check(report.kind === "report" && report.state === "new" && report.text.includes(branches[0]) && report.text.includes(latest), `phase 1: the parent shows "1 of 3 done" and the summary in its inbox ("${report.text}")`);
      await L.click(`rail-${mainId}`);
      await L.until((s) => s.selected === mainId, 5000, "L selected main");
      check((await L.exists(`notice-pull-${report.id}`)) && (await L.exists(`notice-skip-${report.id}`)) && (await L.exists("rollup")), "phase 1: the parent's panel shows Branches and the inbox with Pull and Skip");
      await L.shot("phase01/parent-rollup-inbox.png");

      // Pull with no thread on the parent says so and stays unpulled.
      await L.click(`notice-pull-${report.id}`);
      l = await L.until((s) => /no T3 Code thread yet/.test(s.toast || ""), 5000, "L: pull explains there is no thread");
      check(L.card(l, MAIN).notices[0].state === "new" && !l.lastPullMessage, `phase 1: Pull on a card with no thread says so ("${l.toast}") and stays unpulled`);

      // The lead launches the main card, then pulls the report into that real thread.
      await L.click("pick-model");
      await L.click(`model-opt-${l.modelKeys.indexOf(MODEL)}`);
      await L.click("launch");
      l = await L.until((s) => L.card(s, MAIN)?.threadId, 30000, "L: main launched");
      mainThreadId = L.card(l, MAIN).threadId;
      extraThreadsToArchive.push({ dataDir: dataL, threadId: mainThreadId });
      await L.click(`notice-pull-${report.id}`);
      l = await L.until((s) => L.card(s, MAIN)?.notices[0]?.state === "pulled", 30000, "L: report pulled");
      check(l.lastPullMessage.startsWith("Report from the board:") && l.lastPullMessage.includes(latest), "phase 1: Pull sends the report into the parent's own T3 thread, then marks it pulled");
      const lt = JSON.parse(readFileSync(path.join(dataL, "auth.json"), "utf8")).tokens.access_token;
      const read = await waitFor(async () => {
        const r = await mcp(lt, "t3_thread_read", { threadId: L.card(l, MAIN).threadId });
        return JSON.stringify(r).includes("Report from the board") && r;
      }, 30000, "the report reaches the T3 thread");
      check(!!read, "phase 1: T3 Code's own thread holds the pulled report (read back with t3_thread_read)");

      // A second report, skipped.
      await W.click(`rail-${ids[1]}`);
      await W.until((s) => s.selected === ids[1], 5000, "W selected branch 2");
      await W.click("mark-done");
      await W.until((s) => s.finishing === ids[1], 5000, "W: summary asked");
      await W.type("in-summary", "Not needed after all.");
      await W.click("done-confirm");
      l = await L.until((s) => L.card(s, MAIN)?.rollup === "2 of 3 done" && L.card(s, MAIN).notices.length === 2, 10000, "L: second report");
      const second = L.card(l, MAIN).notices.find((n) => n.state === "new");
      check(second.text.includes("Not needed after all."), "phase 1: a typed summary reaches the parent too");
      await L.click(`notice-skip-${second.id}`);
      l = await L.until((s) => L.card(s, MAIN).notices.find((n) => n.id === second.id)?.state === "skipped", 10000, "L: skipped");
      check(l.lastPullMessage.includes(latest) && !l.lastPullMessage.includes("Not needed"), "phase 1: Skip marks it skipped and sends nothing to the thread");

      // Each save adds one to the spec version.
      await L.click("spec-edit");
      await L.type("in-spec", " Round half up.");
      await L.click("spec-save");
      l = await L.until((s) => L.card(s, MAIN)?.spec?.version === 2, 10000, "spec v2");
      check(L.card(l, MAIN).spec.text.includes("Round half up.") && L.card(l, MAIN).spec.text.includes(SPEC), "phase 1: saving the spec again makes it v2");
    }

    if (runs(11)) {
      console.log("scenario 11: phase 5, shared files across open PRs");
      const lt = JSON.parse(readFileSync(path.join(dataL, "auth.json"), "utf8")).tokens.access_token;
      const prRead = await mcp(lt, "pull_request_read", { include: ["diff"] }).catch((e) => ({ error: e.message }));
      console.log(`  pull_request_read from an outside client: ${JSON.stringify(prRead).slice(0, 600)}`);
      check(prRead.jsonrpc === "2.0" && (prRead.result || prRead.error), "phase 5: T3 Code answers pull_request_read from an outside client (reply logged above)");
      if (mainThreadId) {
        // T3 Code's reply asks for threadId; the tool's schema has none. One call on our own thread without PRs settles it.
        const withThread = await mcp(lt, "pull_request_read", { threadId: mainThreadId, include: ["diff"] }).catch((e) => ({ error: e.message }));
        console.log(`  pull_request_read with threadId: ${JSON.stringify(withThread).slice(0, 600)}`);
      }

      // Real PRs are not available: Rex drives two cards and writes their PR facts, as a bridge would.
      const raw = await rawSession(roomPort, planRoom, planSecret, rex);
      const now = () => new Date().toISOString();
      const cards = [
        { title: `Pay page ${TAG}`, files: ["src/pay.ts", "src/shared/price.ts"] },
        { title: `Cart page ${TAG}`, files: ["src/cart.ts", "src/shared/price.ts"] },
      ].map((c, i) => ({ ...c, id: randomUUID(), x: 1200 + i * 300, number: 40 + i }));
      const facts = (c, state) => ({
        run: "idle",
        pendingRequests: 0,
        pullRequests: [{ number: c.number, url: `https://github.com/example/shop/pull/${c.number}`, title: c.title, state, review: null, files: c.files }],
        latest: null,
        seenAt: now(),
      });
      for (const c of cards) {
        raw.send({ op: "card.add", card: { id: c.id, kind: "thread", x: c.x, y: 100, updatedAt: now(), ownerId: rex.id, parentId: null, title: c.title, goal: "", t3: null, facts: null, closed: null } });
        raw.send({ op: "card.patch", id: c.id, patch: { t3: { environmentId: "env-e2e", threadId: `thread-${c.id}` }, facts: facts(c, "open") } });
      }
      l = await L.until((s) => cards.every((c) => L.card(s, c.title)?.collisions.length === 1), 10000, "L: both cards warn");
      check(!raw.replies.some((r) => r.t === "refused"), "phase 5: the room takes PR facts with files from the card's driver");
      const [a, b] = cards.map((c) => L.card(l, c.title).collisions[0]);
      check(
        a.with === cards[1].title && b.with === cards[0].title && JSON.stringify(a.files) === '["src/shared/price.ts"]' && JSON.stringify(b.files) === '["src/shared/price.ts"]',
        "phase 5: both cards warn, each naming the other branch and the shared file",
      );
      await L.click(`rail-${cards[0].id}`);
      await L.until((s) => s.selected === cards[0].id, 5000, "L selected the pay card");
      check(await L.exists("collision-0"), "phase 5: the panel shows the warning");
      await L.click("view-map");
      await L.shot("phase01/collision.png");
      raw.send({ op: "card.patch", id: cards[1].id, patch: { facts: facts(cards[1], "merged") } });
      l = await L.until((s) => cards.every((c) => L.card(s, c.title)?.collisions.length === 0), 10000, "L: warnings clear");
      check(!(await L.exists("collision-0")), "phase 5: the warning clears on both cards when one PR is merged");
      raw.close();
    }
  }

  // Scenario 12, phase 2: context maps. A Notion tree of 50 pages through the app's direct connection,
  // summaries from real helper threads on the user's own agent, the pull server, refresh, scope and notices.
  if (runs(12)) {
    treeMcp = await startFakeMcpServer({ mode: "notion-tree" });
    const tree = treeMcp.control.tree;
    const shots = SHOTS ? path.join(SHOTS, "phase2") : null;
    const dataP = path.join(tmp, "maps-lead");
    const dataQ = path.join(tmp, "maps-member");
    extraDirs.push(dataP, dataQ);
    const P = new App("P", dataP, { COLLABCORE_ROOM_URL: roomUrl, COLLABCORE_MCP_NOTION_URL: treeMcp.url });
    const Q = new App("Q", dataQ, { COLLABCORE_ROOM_URL: roomUrl, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
    apps.push(P, Q);
    P.start();
    Q.start();
    const rpc = async (server, method, params, token = server.token) => {
      const res = await fetch(server.url, { method: "POST", headers: { "Content-Type": "application/json", Authorization: `Bearer ${token}` }, body: JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }) });
      return { status: res.status, body: res.status === 200 ? await res.json() : null };
    };
    const tool = async (server, name, args) => (await rpc(server, "tools/call", { name, arguments: args })).body?.result?.structuredContent;
    const mapOf = (s) => s.contextMaps.maps[0];
    const itemOf = (s, id) => mapOf(s)?.items.find((i) => i.id === id);

    console.log("scenario 12 setup: stored board, T3 Code, Notion through the app's own connection");
    await P.until((s) => s.screen === "name", 20000, "first run");
    await P.type("in-name", "Pia");
    await P.click("continue");
    await P.until((s) => s.screen === "pick", 5000, "pick a board");
    await P.type("in-board", `Map board ${TAG}`);
    await P.click("sharing-opt-stored");
    await P.until((s) => s.createSharingMode === "stored", 5000, "stored sharing picked");
    await P.click("create-board");
    let p = await P.until((s) => s.screen === "board" && s.live && s.sharingMode === "stored", 20000, "stored board open");
    p = await connectT3(P);
    const piaId = p.me.id;
    await P.click("share-link");
    const mapLink = (await P.state()).clipboard;
    await Q.until((s) => s.screen === "name", 20000, "first run");
    await Q.type("in-name", "Quin");
    await Q.click("continue");
    await Q.until((s) => s.screen === "pick", 5000, "pick a board");
    await Q.type("in-link", mapLink);
    await Q.click("join-board");
    await Q.until((s) => s.screen === "board" && s.live, 20000, "Quin joined");
    await P.until((s) => s.online.includes("Quin") && s.boardOwner === "Pia", 10000, "Quin online, Pia owns the board");

    await P.click("view-context");
    await P.click("board-ctx-add");
    await P.until((s) => s.contextMenu, 5000, "context menu");
    await P.click("ctx-menu-notion");
    await P.until((s) => s.sourceConnect?.stage === "signing-in" && s.webview?.current?.startsWith(`${treeMcp.origin}/authorize`), 20000, "Notion sign-in page");
    await P.webClick("Approve access", false, "source-connect-view");
    await P.until((s) => s.connectedSources?.includes("notion") && s.contextPicker && !s.contextPicker.loading, 20000, "Notion connected");
    await P.click("ctx-picker-cancel");
    check(true, "phase 2: P connected Notion through the app's own MCP connection");

    console.log("scenario 12: build a map from one parent link");
    await P.click("map-add");
    p = await P.until((s) => s.contextMaps.formOpen, 5000, "map form");
    check(p.contextMaps.model === MODEL, `phase 2: the map form picks the cheapest model by default (${p.contextMaps.model})`);
    check(await P.exists("map-model"), "phase 2: the form shows which model writes the summaries");
    treeMcp.control.resetCounts();
    const t0 = Date.now();
    await P.type("in-map-url", tree.rootUrl);
    await P.click("map-build");
    const want = tree.list();
    p = await P.until(
      (s) => (mapOf(s)?.items.length === want.length && Object.keys(s.contextMaps.busy).length === 0) || Object.keys(s.contextMaps.errors).length > 0,
      20 * 60000,
      "map built with every page",
    );
    check(Object.keys(p.contextMaps.errors).length === 0, `phase 2: the map built with no error ${JSON.stringify(p.contextMaps.errors)}`);
    console.log(`  built in ${Math.round((Date.now() - t0) / 1000)} s with ${p.contextMaps.jobsStarted} helper threads`);
    let map = mapOf(p);
    const mapId = map.id;
    check(map.items.length === 50 && want.every((w) => itemOf(p, w.id)?.title === w.title && itemOf(p, w.id).parentId === w.parentId), "phase 2: a Notion tree of 50 pages became one map with the same tree");
    check(map.title === "Platform docs" && map.source === "Notion" && map.by === piaId && typeof map.refreshedAt === "string", "phase 2: the map names its source, title, adder and refresh time");
    check((treeMcp.control.stats.perTool["notion-fetch"] ?? 0) === 50, `phase 2: the app crawled by plain code, one notion-fetch per page (${treeMcp.control.stats.perTool["notion-fetch"]})`);
    check(map.items.every((i) => i.summary.trim().length > 0 && i.summary.length <= 400), "phase 2: every page has a summary of at most 400 characters");
    check(
      map.items.every((i) => i.ingested.by === piaId && i.ingested.model === MODEL.split("/")[1] && i.ingested.at && i.editedAt === want.find((w) => w.id === i.id).editedAt && i.url.startsWith("https://www.notion.so/")),
      "phase 2: every page carries provenance: source link, edit time, who ingested it, with which model, and when",
    );
    // Contract match rule: every endpoint of the page is listed, and the names overlap by at least 80% (Jaccard).
    const jaccard = (a, b) => {
      const A = new Set(a), B = new Set(b);
      return [...A].filter((x) => B.has(x)).length / new Set([...A, ...B]).size;
    };
    const quotesApi = tree.idByTitle("Quotes API");
    for (const title of ["Quotes API", "Claims API", "Payments API"]) {
      const id = tree.idByTitle(title);
      const got = itemOf(p, id).contracts, exp = tree.contractsOf(id);
      const endpoints = exp.filter((n) => !n.includes(" > "));
      check(endpoints.every((e) => got.includes(e)) && jaccard(got, exp) >= 0.8, `phase 2: ${title} contracts match the page (Jaccard ${jaccard(got, exp).toFixed(2)}): ${JSON.stringify(got)}`);
    }
    check(itemOf(p, tree.idByTitle("Fraud signals")).contracts.length === 0, "phase 2: a page with no endpoints has no contracts");
    const [dupA, dupB] = tree.duplicateIds;
    const dupMarked = map.items.filter((i) => i.duplicateOf).map((i) => `${i.title} -> ${itemOf(p, i.duplicateOf)?.title}`);
    check(itemOf(p, dupA).duplicateOf === dupB || itemOf(p, dupB).duplicateOf === dupA, `phase 2: the two "final spec" pages are marked as near-duplicates (all hints: ${JSON.stringify(dupMarked)})`);
    p = await P.until((s) => s.contextMaps.uploads >= 50, 60000, "raw copies uploaded");
    check(map.items.every((i) => i.hasLocalText && /^m[0-9a-f]{40}$/.test(i.contentId) && /^[0-9a-f]{64}$/.test(i.hash)) && p.contextMaps.uploadErrors.length === 0, "phase 2: raw copies cached locally and uploaded encrypted to the stored board (contentId and hash on every page)");

    // Every helper thread was archived (the way scenario 2b proves it, plus a read of each thread).
    const pToken = JSON.parse(readFileSync(path.join(dataP, "auth.json"), "utf8")).tokens.access_token;
    const provedArchived = async (ids) => {
      for (const id of ids) {
        const r = await mcp(pToken, "t3_thread_read", { threadId: id, limit: 1 });
        const t = r?.result?.structuredContent?.thread;
        if (!t || t.archived !== true) return `${id}: ${JSON.stringify(t ? { archived: t.archived, status: t.status } : r?.result ?? r)}`;
      }
      const listed = await mcp(pToken, "t3_thread_list", { allProjects: true, limit: 50 });
      const threads = listed?.result?.structuredContent?.threads;
      if (!Array.isArray(threads)) return `thread list: ${JSON.stringify(listed).slice(0, 200)}`;
      // Only the helper threads this run launched: other runs' "Summarise map" threads are not ours to judge.
      const active = threads.filter((t) => ids.includes(t.threadId));
      return active.length ? `still listed: ${active.map((t) => `${t.threadId} (${t.title})`).join(", ")}` : null;
    };
    const jobThreads = p.contextMaps.jobThreads;
    check(jobThreads.length === p.contextMaps.jobsStarted && jobThreads.length >= 7, `phase 2: summaries ran in ${jobThreads.length} helper threads (batches of 8)`);
    const archivedErr = await waitFor(async () => ((await provedArchived(jobThreads)) === null ? "ok" : null), 30000, "helper threads archived").catch(async () => provedArchived(jobThreads));
    check(archivedErr === "ok", `phase 2: every helper thread is archived (${archivedErr})`);

    let q = await Q.until((s) => mapOf(s)?.items.length === 50 && mapOf(s).items.every((i) => i.summary.length > 0), 20000, "Q sees the map");
    check(mapOf(q).items.every((i) => i.summary === itemOf(p, i.id).summary && i.ingested.model === itemOf(p, i.id).ingested.model), "phase 2: a second member sees the map with summaries and provenance");
    check(mapOf(q).items.every((i) => !i.hasLocalText), "phase 2: the second member has no raw copies until a thread asks");

    await P.reveal(`map-${mapId}`);
    await P.snapTo(shots, "map-tree.png");
    const fraudId = tree.idByTitle("Fraud signals");
    await P.click(`map-item-${fraudId}`);
    p = await P.until((s) => s.contextMaps.openItem?.[1] === fraudId, 5000, "page open");
    check(await P.exists("map-page-detail"), "phase 2: a page opens with its provenance");
    await P.reveal("map-page-detail");
    await P.snapTo(shots, "map-page-provenance.png");

    console.log("scenario 12: cards, spec and scope");
    const rootId = await newCard(P, "Quote work", "Ship the quote flow");
    await P.click("spec-edit");
    await P.type("in-spec", "Quotes use the Quotes API. Amounts are in cents.");
    await P.click("spec-save");
    await P.until((s) => P.card(s, "Quote work")?.spec?.version === 1 || s.cards.find((c) => c.id === rootId)?.spec, 10000, "spec saved");
    const quoteBranch = await newCard(P, "Quote API branch", "Build POST /quotes", { parent: rootId });
    const claimsBranch = await newCard(P, "Fraud branch", "Fraud signals for claims", { parent: rootId });
    // Scope: the Quote branch covers the Quotes API page, the Fraud branch covers the Fraud signals page.
    const pickPage = async (cardId, itemId) => {
      await P.click(`rail-${cardId}`);
      await P.until((s) => s.selected === cardId, 5000, "card selected");
      if (!(await P.exists(`scope-item-${itemId}`))) await P.click(`scope-pages-${mapId}`);
      await P.click(`scope-item-${itemId}`);
    };
    await pickPage(quoteBranch, quotesApi);
    await P.until((s) => s.contextMaps.maps[0].usedBy.includes(quoteBranch), 10000, "quote scope saved");
    await pickPage(claimsBranch, fraudId);
    p = await P.until((s) => s.contextMaps.maps[0].usedBy.includes(claimsBranch), 10000, "fraud scope saved");
    check(mapOf(p).usedBy.length === 2, "phase 2: the map shows which branches use it");
    await P.reveal("scope");
    await P.snapTo(shots, "scope-picker.png");
    check(p.selectedLaunchPreview.includes("Fraud signals") && p.selectedLaunchPreview.includes(itemOf(p, fraudId).summary.slice(0, 60)) && !p.selectedLaunchPreview.includes(quotesApi), "phase 2: the launch message holds the scoped page title and summary, and not other pages");
    check(p.selectedLaunchPreview.includes("get_page"), "phase 2: the launch message says how to get a full page");

    console.log("scenario 12: the pull server");
    const srv = p.contextMaps.pullServer;
    check((await rpc(srv, "tools/list", {}, "wrong-token")).status === 401, "pull server: a wrong token is refused");
    const init = (await rpc(srv, "initialize", { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "e2e", version: "1" } })).body;
    const names = (await rpc(srv, "tools/list", {})).body?.result?.tools?.map((t) => t.name);
    check(init?.result?.serverInfo?.name === "collabcore" && JSON.stringify(names) === JSON.stringify(["list_context", "get_page", "get_spec", "list_notices", "list_decisions", "send_proposal", "get_frame", "list_open_items", "get_item", "get_ingest_skill"]), "pull server: MCP initialize and tools/list (list_context, get_page, get_spec, list_notices, list_decisions, send_proposal, get_frame, list_open_items, get_item, get_ingest_skill)");
    let full = 0;
    for (const w of tree.list()) if ((await tool(srv, "get_page", { id: `${mapId}/${w.id}` }))?.text === tree.render(w.id)) full += 1;
    check(full === 50, `pull server: get_page returns the full text of every page (${full} of 50)`);
    const scoped = await tool(srv, "list_context", { cardId: quoteBranch });
    check(scoped?.pages?.length === 1 && scoped.pages[0].pageId === quotesApi && scoped.pages[0].summary, "pull server: list_context for a card returns only its scope");
    check((await tool(srv, "list_context", {}))?.pages?.length === 50, "pull server: list_context with no card lists the whole map");
    const spec = await tool(srv, "get_spec", { cardId: quoteBranch });
    check(spec?.text === "Quotes use the Quotes API. Amounts are in cents." && spec.version === 1 && spec.rootCardId === rootId, "pull server: get_spec returns the root card's spec for a branch");
    q = await Q.state();
    const qPage = await tool(q.contextMaps.pullServer, "get_page", { id: fraudId });
    check(qPage?.text === tree.render(fraudId), "pull server: the second member's get_page downloads and decrypts the page from the content store");

    console.log("scenario 12: refresh after one page edit");
    const notices = (s, card) => s.cards.find((c) => c.id === card)?.notices ?? [];
    const jobs0 = p.contextMaps.jobsStarted;
    const summaryAt = Object.fromEntries(map.items.map((i) => [i.id, i.ingested.at]));
    tree.editPage(fraudId, "Fraud signals for Claims. A claim filed within 3 days of a new policy is always flagged for review. UNIQUE_FRAUD_V2");
    treeMcp.control.resetCounts();
    await P.click("view-context");
    await P.click(`map-refresh-${mapId}`);
    p = await P.until((s) => itemOf(s, fraudId).editedAt === tree.get(fraudId).editedAt && !s.contextMaps.busy[mapId], 10 * 60000, "refresh after edit");
    check((treeMcp.control.stats.perTool["notion-fetch"] ?? 0) === 50, "refresh: the app re-read the whole tree");
    check(p.contextMaps.jobsStarted === jobs0 + 1, `refresh: one summary job for the one changed page (${p.contextMaps.jobsStarted - jobs0})`);
    check(mapOf(p).items.filter((i) => i.ingested.at !== summaryAt[i.id]).map((i) => i.id).join() === fraudId, "refresh: only the edited page was re-summarised (its ingest time moved, no other did)");
    p = await P.until((s) => notices(s, claimsBranch).some((n) => n.kind === "heads-up"), 15000, "heads-up on the fraud branch");
    check(notices(p, quoteBranch).length === 0, "refresh: the branch with the page in scope got a heads-up; the unrelated branch got none");
    await P.click(`rail-${claimsBranch}`);
    await P.until((s) => s.selected === claimsBranch, 5000, "fraud branch selected");
    await P.reveal("inbox");
    await P.snapTo(shots, "inbox-heads-up.png");

    console.log("scenario 12: refresh after a contract change");
    const jobs1 = p.contextMaps.jobsStarted;
    tree.addField(quotesApi, "POST /quotes", "currency", "request");
    await P.click("view-context");
    await P.click(`map-refresh-${mapId}`);
    p = await P.until((s) => itemOf(s, quotesApi).editedAt === tree.get(quotesApi).editedAt && !s.contextMaps.busy[mapId], 10 * 60000, "refresh after field change");
    check(p.contextMaps.jobsStarted === jobs1 + 1 && itemOf(p, quotesApi).contracts.includes("POST /quotes > currency"), "refresh: the new field shows in the page's contracts");
    p = await P.until((s) => (s.proposals ?? []).some((x) => x.by === "room" && x.target?.id === `${mapId}/${quotesApi}`), 15000, "room-made proposal");
    const prop = p.proposals.find((x) => x.by === "room" && x.target?.id === `${mapId}/${quotesApi}`);
    check(prop.state === "open" && prop.target.kind === "contract" && prop.added.includes("POST /quotes > currency") && prop.to === rootId, `refresh: the contract change made an open room proposal on the root card (added ${JSON.stringify(prop.added)}, removed ${JSON.stringify(prop.removed)})`);

    console.log("scenario 12: add and delete child pages");
    const claimsArea = tree.idByTitle("Claims");
    const gone = tree.idByTitle("Refund policy");
    const added = tree.addChild(claimsArea, "Claims glossary", "Words the claims team uses. UNIQUE_GLOSSARY_V1");
    tree.deletePage(gone);
    const jobs2 = p.contextMaps.jobsStarted;
    await P.click("view-context");
    await P.click(`map-refresh-${mapId}`);
    p = await P.until((s) => itemOf(s, added) && !itemOf(s, gone) && !s.contextMaps.busy[mapId], 10 * 60000, "refresh after add and delete");
    check(itemOf(p, added).parentId === claimsArea && itemOf(p, added).summary.length > 0 && mapOf(p).items.length === tree.list().length, "refresh: the added child page shows in the map with a summary, the deleted one is gone");
    check(p.contextMaps.jobsStarted === jobs2 + 1, "refresh: the added page and the parents whose edit time moved were summarised in one job");
    q = await Q.until((s) => itemOf(s, added) && !itemOf(s, gone), 15000, "Q sees the add and delete");
    check(true, "refresh: the second member sees the added and deleted pages");

    console.log("scenario 12: a refresh with no change");
    const jobs3 = p.contextMaps.jobsStarted, ops3 = p.contextMaps.itemOps;
    treeMcp.control.resetCounts();
    await P.click("view-context");
    await P.click(`map-refresh-${mapId}`);
    p = await P.until((s) => s.contextMaps.checked[mapId] && !s.contextMaps.busy[mapId], 60000, "no-change refresh");
    check(p.contextMaps.jobsStarted === jobs3 && p.contextMaps.itemOps === ops3 && (treeMcp.control.stats.perTool["notion-fetch"] ?? 0) === tree.list().length, "refresh: no change re-reads the tree but sends no item ops and starts no helper thread");
    const allErr = await provedArchived(p.contextMaps.jobThreads);
    check(allErr === null, `phase 2: all ${p.contextMaps.jobThreads.length} helper threads of the scenario are archived (${allErr})`);
    console.log(`  helper threads in scenario 12: ${p.contextMaps.jobThreads.length} on ${MODEL}`);
  }

  // ---- Scenario 13 (CollabCore phase 3 and work with no PR): notices, proposals, the decision log, a thread's own tools. ----
  // Sol (S) makes a stored board and owns it. Rae (R) joins with T3 Code and Notion, builds a small map and plans the cards.
  if (runs(13)) {
    treeMcp13 = await startFakeMcpServer({ mode: "notion-tree" });
    const tree = treeMcp13.control.tree;
    // A small tree keeps the summary jobs short: the root, the Quotes area, its API page and two topic pages.
    for (const t of ["Policies", "Payments", "Claims", "Identity", "Underwriting", "Quote expiry", "Broker notes", "Referral flow", "Quote PDF layout", "Rate table updates", "Quote API final spec", "Quote API - FINAL spec v2"]) {
      tree.deletePage(tree.idByTitle(t));
    }
    const shots = SHOTS ? path.join(SHOTS, "phase3") : null;
    const dataR = path.join(tmp, "p3-rae");
    const dataS = path.join(tmp, "p3-sol");
    extraDirs.push(dataR, dataS);
    // The test build reads this card id -> folder map in place of a thread's worktree (see t3.rs test_worktree).
    const worktreesFile = path.join(tmp, "p3-worktrees.json");
    writeFileSync(worktreesFile, "{}");
    const R = new App("R", dataR, { COLLABCORE_ROOM_URL: roomUrl, COLLABCORE_MCP_NOTION_URL: treeMcp13.url, COLLABCORE_TEST_WORKTREES: worktreesFile });
    const S = new App("S", dataS, { COLLABCORE_ROOM_URL: roomUrl, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
    apps.push(R, S);
    R.start();
    S.start();
    const rpc = async (server, method, params, token = server.token) => {
      const res = await fetch(server.url, { method: "POST", headers: { "Content-Type": "application/json", Authorization: `Bearer ${token}` }, body: JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }) });
      return { status: res.status, body: res.status === 200 ? await res.json() : null };
    };
    const callTool = async (server, name, args) => (await rpc(server, "tools/call", { name, arguments: args })).body?.result;
    const mapOf = (s) => s.contextMaps.maps[0];
    const itemOf = (s, id) => mapOf(s)?.items.find((i) => i.id === id);
    const cardOf = (s, id) => s.cards.find((c) => c.id === id);
    const notices = (s, id) => cardOf(s, id)?.notices ?? [];
    const propOf = (s, id) => (s.proposals ?? []).find((p) => p.id === id);
    const select = async (app, id) => {
      await app.click(`rail-${id}`);
      await app.until((s) => s.selected === id, 5000, `${id} selected`);
    };
    const snap = async (app, id, file) => {
      if (id) await app.reveal(id);
      await app.snapTo(shots, file);
    };
    const threadText = async (dataDir, threadId) => {
      const token = JSON.parse(readFileSync(path.join(dataDir, "auth.json"), "utf8")).tokens.access_token;
      const r = await mcp(token, "t3_thread_read", { threadId, limit: 50 });
      return JSON.stringify(r?.result?.structuredContent?.items ?? []);
    };

    console.log("scenario 13 setup: Sol owns a stored board; Rae joins with T3 Code and Notion");
    await S.until((s) => s.screen === "name", 20000, "first run");
    await S.type("in-name", "Sol");
    await S.click("continue");
    await S.until((s) => s.screen === "pick", 5000, "pick a board");
    await S.type("in-board", `Phase 3 board ${TAG}`);
    await S.click("sharing-opt-stored");
    await S.until((s) => s.createSharingMode === "stored", 5000, "stored sharing picked");
    await S.click("create-board");
    let s = await S.until((x) => x.screen === "board" && x.live && x.sharingMode === "stored", 20000, "stored board open");
    const solId = s.me.id;
    await S.click("share-link");
    const boardLink = (await S.state()).clipboard;
    await R.until((x) => x.screen === "name", 20000, "first run");
    await R.type("in-name", "Rae");
    await R.click("continue");
    await R.until((x) => x.screen === "pick", 5000, "pick a board");
    await R.type("in-link", boardLink);
    await R.click("join-board");
    await R.until((x) => x.screen === "board" && x.live, 20000, "Rae joined");
    let r = await connectT3(R);
    await S.until((x) => x.online.includes("Rae") && x.boardOwner === "Sol", 10000, "Rae online, Sol owns the board");

    await R.click("view-context");
    await R.click("board-ctx-add");
    await R.until((x) => x.contextMenu, 5000, "context menu");
    await R.click("ctx-menu-notion");
    await R.until((x) => x.sourceConnect?.stage === "signing-in" && x.webview?.current?.startsWith(`${treeMcp13.origin}/authorize`), 20000, "Notion sign-in page");
    await R.webClick("Approve access", false, "source-connect-view");
    await R.until((x) => x.connectedSources?.includes("notion") && x.contextPicker && !x.contextPicker.loading, 20000, "Notion connected");
    await R.click("ctx-picker-cancel");
    await R.click("map-add");
    await R.until((x) => x.contextMaps.formOpen, 5000, "map form");
    await R.type("in-map-url", tree.rootUrl);
    await R.click("map-build");
    const want = tree.list();
    r = await R.until((x) => (mapOf(x)?.items.length === want.length && Object.keys(x.contextMaps.busy).length === 0) || Object.keys(x.contextMaps.errors).length > 0, 10 * 60000, "small map built");
    check(Object.keys(r.contextMaps.errors).length === 0 && mapOf(r).items.length === 5, `phase 3 setup: a map of ${want.length} pages built (${JSON.stringify(r.contextMaps.errors)})`);
    const mapId = mapOf(r).id;
    const quotesApi = tree.idByTitle("Quotes API");
    const rating = tree.idByTitle("Rating factors");
    const discounts = tree.idByTitle("Discount rules");
    let jobThreads = [...r.contextMaps.jobThreads];

    console.log("scenario 13: cards, scopes and contract names");
    const root = await newCard(R, "Quote flow", "Ship quotes end to end");
    const fe = await newCard(R, "Quote form", "Reply with the single word OK.", { parent: root });
    const be = await newCard(R, "Quote service", "Build POST /quotes", { parent: root, assignee: solId });
    const docs = await newCard(R, "Quote docs", "Reply with the single word OK.", { parent: root });
    const research = await newCard(R, "Quote research", "Compare quote engines", { parent: root });
    const pickPage = async (cardId, itemId) => {
      await select(R, cardId);
      if (!(await R.exists(`scope-item-${itemId}`))) await R.click(`scope-pages-${mapId}`);
      await R.click(`scope-item-${itemId}`);
      await R.until((x) => cardOf(x, cardId)?.sources.includes(`${mapId}/${itemId}`), 10000, "scope saved");
    };
    const addEndpoint = async (cardId, name) => {
      await select(R, cardId);
      await R.type("in-endpoint", name);
      await R.click("endpoint-add");
      await R.until((x) => cardOf(x, cardId)?.endpoints.includes(name), 10000, `${name} on ${cardId}`);
    };
    for (const id of [quotesApi, rating, discounts]) await pickPage(fe, id);
    await pickPage(be, quotesApi);
    await addEndpoint(fe, "POST /quotes");
    await addEndpoint(be, "POST /quotes");
    s = await S.until((x) => cardOf(x, be)?.endpoints.includes("POST /quotes") && cardOf(x, fe)?.endpoints.includes("POST /quotes"), 10000, "S sees the contract names");
    check(true, "phase 3: the creator edits a card's contract names next to its scope picker; the other member sees them");
    await snap(R, "endpoints", "scope-and-contracts.png");

    // Two real threads on the cheapest model; the test build points their cards at two test git repos.
    const git = (dir, ...args) => execFileSync("git", ["-C", dir, "-c", "user.name=e2e", "-c", "user.email=e2e@example.com", ...args], { encoding: "utf8" });
    const makeRepo = (name, branch, extra) => {
      const dir = path.join(tmp, name);
      mkdirSync(dir);
      git(dir, "init", "-q", "-b", "main");
      writeFileSync(path.join(dir, "shared.txt"), "base\n");
      writeFileSync(path.join(dir, "readme.txt"), "base\n");
      git(dir, "add", ".");
      git(dir, "commit", "-q", "-m", "base");
      git(dir, "checkout", "-q", "-b", branch);
      writeFileSync(path.join(dir, "shared.txt"), `${branch}\n`);
      writeFileSync(path.join(dir, extra), "new\n");
      git(dir, "add", ".");
      git(dir, "commit", "-q", "-m", branch);
      return dir;
    };
    const repoFe = makeRepo("p3-repo-form", "form-change", "form.txt");
    const repoDocs = makeRepo("p3-repo-docs", "docs-change", "guide.md");
    writeFileSync(worktreesFile, JSON.stringify({ [fe]: repoFe, [docs]: repoDocs }));
    const launchOn = async (cardId) => {
      await select(R, cardId);
      await R.click("pick-project");
      await R.click(`project-opt-${(await R.state()).projects.indexOf("No project")}`);
      await R.click("pick-model");
      await R.click(`model-opt-${(await R.state()).modelKeys.indexOf(MODEL)}`);
      await R.click("launch");
      const x = await R.until((y) => cardOf(y, cardId)?.threadId, 30000, `${cardId} launched`);
      const threadId = cardOf(x, cardId).threadId;
      extraThreadsToArchive.push({ dataDir: dataR, threadId });
      return threadId;
    };
    const feThread = await launchOn(fe);
    const docsThread = await launchOn(docs);
    {
      const token = JSON.parse(readFileSync(path.join(dataR, "auth.json"), "utf8")).tokens.access_token;
      const detail = (await mcp(token, "t3_thread_read", { threadId: feThread, limit: 1 }))?.result?.structuredContent?.thread ?? {};
      console.log(`  T3 thread detail of a launched thread: branch=${JSON.stringify(detail.branch)} worktreePath=${JSON.stringify(detail.worktreePath)} projectId=${JSON.stringify(detail.projectId)}`);
    }

    console.log("scenario 13: no-PR work, shared files from local git");
    r = await R.until(
      (x) => cardOf(x, fe)?.collisions.some((c) => c.with === "Quote docs" && c.files.includes("shared.txt")) && cardOf(x, docs)?.collisions.some((c) => c.with === "Quote form" && c.files.includes("shared.txt")),
      90000,
      "collision from local git",
    );
    check(
      JSON.stringify(cardOf(r, fe).files) === JSON.stringify(["form.txt", "shared.txt"]) && JSON.stringify(cardOf(r, docs).files) === JSON.stringify(["guide.md", "shared.txt"]),
      `no PR: the bridge reads each branch's changed files with local git (${JSON.stringify(cardOf(r, fe).files)}, ${JSON.stringify(cardOf(r, docs).files)})`,
    );
    s = await S.until((x) => cardOf(x, fe)?.collisions.length === 1 && cardOf(x, docs)?.collisions.length === 1, 10000, "S sees the collision");
    check(cardOf(s, fe).collisions[0].with === "Quote docs" && cardOf(s, docs).collisions[0].with === "Quote form" && cardOf(s, fe).collisions[0].files.join() === "shared.txt", "no PR: both cards warn about shared.txt and name the other branch, with no PR on either, for both members");
    await select(R, fe);
    check(await R.exists("collision-0"), "no PR: the panel shows the shared-files warning");
    await snap(R, "collision-0", "collision-no-pr.png");
    git(repoDocs, "checkout", "-q", "main");
    r = await R.until((x) => cardOf(x, fe)?.collisions.length === 0 && cardOf(x, docs)?.collisions.length === 0, 150000, "collision clears");
    check(cardOf(r, docs).files.length === 0, "no PR: the warning clears when one branch's change is gone");

    console.log("scenario 13: a wording change reaches only the affected branches");
    tree.editPage(rating, "Rating factors for Quotes. Drivers under 25 pay a 20% loading. UNIQUE_RATING_V2");
    tree.editPage(discounts, "Discount rules for Quotes. Multi-car policies get 10% off. UNIQUE_DISCOUNT_V2");
    await R.click("view-context");
    await R.click(`map-refresh-${mapId}`);
    r = await R.until((x) => itemOf(x, rating).editedAt === tree.get(rating).editedAt && itemOf(x, discounts).editedAt === tree.get(discounts).editedAt && !x.contextMaps.busy[mapId], 10 * 60000, "refresh after wording edits");
    r = await R.until((x) => notices(x, fe).filter((n) => n.kind === "heads-up").length === 2, 15000, "two heads-ups on the form branch");
    check([be, docs, research, root].every((id) => notices(r, id).length === 0), "phase 3: a wording change reaches only the branch whose scope holds the pages, as heads-up notices; other branches get nothing");
    const huRating = notices(r, fe).find((n) => n.kind === "heads-up" && n.text.includes("Rating factors"));
    const huDiscount = notices(r, fe).find((n) => n.kind === "heads-up" && n.text.includes("Discount rules"));
    check(huRating && huDiscount && huRating.source.includes('Page "Rating factors"'), `phase 3: a notice names its source ("${huRating?.source}")`);
    check(cardOf(r, fe).newNotices === 2 && !cardOf(r, fe).mustReview, "phase 3: the card counts its new notices");
    await select(R, fe);
    await R.click(`notice-skip-${huDiscount.id}`);
    r = await R.until((x) => notices(x, fe).find((n) => n.id === huDiscount.id)?.state === "skipped", 10000, "heads-up skipped");
    check(true, "phase 3: Skip sets a heads-up aside with one click");
    await R.click(`notice-pull-${huRating.id}`);
    r = await R.until((x) => notices(x, fe).find((n) => n.id === huRating.id)?.state === "pulled", 30000, "heads-up pulled");
    check(r.lastPullMessage.startsWith("Heads-up from the board:") && r.lastPullMessage.includes("From: Page"), "phase 3: Pull sends the notice and its source into the card's own thread");
    const pulledIn = await waitFor(async () => ((await threadText(dataR, feThread)).includes("Heads-up from the board") ? true : null), 30000, "pulled text in the thread");
    check(pulledIn, "phase 3: the pulled notice is in the real T3 thread");

    console.log("scenario 13: send a map page to a thread");
    await select(R, fe);
    await R.click("view-context");
    await R.click(`map-item-${rating}`);
    await R.until((x) => x.contextMaps.openItem?.[1] === rating, 5000, "page open");
    await R.click("map-page-send");
    r = await R.until((x) => x.toast === "Sent the page to the thread", 30000, "page sent");
    const pageIn = await waitFor(async () => ((await threadText(dataR, feThread)).includes('Context page \\"Rating factors\\"') ? true : null), 30000, "page in the thread");
    check(pageIn, "maps: Send to thread puts the page's text into the selected card's own thread");

    console.log("scenario 13: proposals, the room's checks, and the discussion");
    await S.click("view-map");
    await select(S, be);
    await S.click("proposal-new");
    await S.until((x) => x.proposalForm === be, 5000, "proposal form");
    await S.type("in-proposal-change", "Add a currency field to quotes");
    await S.type("in-proposal-reason", "Brokers quote in EUR and GBP");
    await S.click("proposal-target-other");
    await S.type("in-proposal-target", "POST /claims");
    await snap(S, "proposal-form", "proposal-form.png");
    await S.click("proposal-send");
    s = await S.until((x) => (x.proposals ?? []).some((p) => p.from === be && p.state === "bounced"), 10000, "out-of-scope proposal bounced");
    const bounced = s.proposals.find((p) => p.from === be && p.state === "bounced");
    check(bounced.check.startsWith("out of scope: contract POST /claims"), `phase 3: a proposal outside the branch's scope bounces with the reason ("${bounced.check}")`);
    s = await S.until((x) => notices(x, be).some((n) => n.kind === "bounce"), 10000, "bounce notice");
    check(notices(s, be).find((n) => n.kind === "bounce").text === bounced.check && (await S.exists(`proposal-check-${bounced.id}`)) && (await S.exists(`proposal-resend-${bounced.id}`)), "phase 3: the sender's card shows the bounce notice and the sent-back proposal with its reason and Edit and send again");
    await snap(S, `proposal-${bounced.id}`, "proposal-bounced.png");
    await select(R, root);
    check(!(await R.exists(`proposal-${bounced.id}`)), "phase 3: a bounced proposal does not reach the parent's discussion");

    await S.click(`proposal-resend-${bounced.id}`);
    s = await S.until((x) => x.proposalForm === be && x.proposalPick === "Other(Contract)", 5000, "form prefilled");
    const targetIx = 1; // Page "Quotes API" is 0, then contract "POST /quotes".
    await S.click(`proposal-target-${targetIx}`);
    s = await S.until((x) => x.proposalPick === 'Scoped(Contract, "POST /quotes")', 5000, "scoped target picked");
    await S.click("proposal-send");
    s = await S.until((x) => (x.proposals ?? []).some((p) => p.from === be && p.state === "open"), 10000, "clean proposal open");
    const open1 = s.proposals.find((p) => p.from === be && p.state === "open");
    check(open1.change === bounced.change && open1.target.id === "POST /quotes" && open1.to === root, "phase 3: the sender edits and sends again as a new proposal; the clean one is open on the parent");
    r = await R.until((x) => propOf(x, open1.id)?.state === "open", 10000, "R sees the open proposal");
    check((await R.exists(`proposal-${open1.id}`)) && (await R.exists(`proposal-approve-${open1.id}`)), "phase 3: the clean proposal lands on the parent card with Approve and Reject for its creator");

    await S.click("proposal-new");
    await S.type("in-proposal-change", "add a currency  field to quotes");
    await S.type("in-proposal-reason", "Same ask again");
    await S.click(`proposal-target-${targetIx}`);
    await S.click("proposal-send");
    s = await S.until((x) => (x.proposals ?? []).some((p) => p.from === be && p.state === "bounced" && p.check?.startsWith("duplicate")), 10000, "duplicate bounced");
    check(s.proposals.find((p) => p.check?.startsWith("duplicate")).check.includes(open1.id), "phase 3: the same change again bounces as a duplicate of the open proposal");

    await R.click(`proposal-reply-open-${open1.id}`);
    await R.type("in-reply", "Which currencies, and who converts?");
    await R.click(`proposal-reply-send-${open1.id}`);
    s = await S.until((x) => propOf(x, open1.id)?.replies.length === 1, 10000, "S sees the reply");
    await S.click(`proposal-reply-open-${open1.id}`);
    await S.type("in-reply", "EUR and GBP; the service converts.");
    await S.click(`proposal-reply-send-${open1.id}`);
    r = await R.until((x) => propOf(x, open1.id)?.replies.length === 2, 10000, "R sees both replies");
    s = await S.until((x) => propOf(x, open1.id)?.replies.length === 2, 10000, "S sees both replies");
    check(
      propOf(r, open1.id).replies.map((x) => x.by).join() === [r.me.id, solId].join() && (await R.exists(`proposal-reply-${open1.id}-1`)) && (await S.exists(`proposal-reply-${open1.id}-1`)),
      "phase 3: replies show for both members, with who wrote them",
    );

    await R.click("view-map");
    await R.click(`proposal-approve-${open1.id}`);
    await R.type("in-why", "Brokers need it; amounts stay in cents per currency");
    await snap(R, `proposal-resolve-${open1.id}`, "proposal-discussion-approve.png");
    await R.click(`proposal-resolve-${open1.id}`);
    r = await R.until((x) => propOf(x, open1.id)?.state === "approved" && (x.decisions ?? []).some((d) => d.proposalId === open1.id), 10000, "approved");
    const d1 = r.decisions.find((d) => d.proposalId === open1.id);
    check(d1.outcome === "approved" && d1.byName === "Rae" && d1.why === "Brokers need it; amounts stay in cents per currency", "phase 3: the parent's creator approves with a why; the room logs the decision");
    r = await R.until((x) => notices(x, fe).some((n) => n.kind === "must-review") && notices(x, be).some((n) => n.kind === "must-review"), 10000, "must review on both branches");
    check([docs, research, root].every((id) => !notices(r, id).some((n) => n.kind === "must-review")), "phase 3: the approved contract change is must review on the front-end and the back-end branch and on no unrelated card");
    s = await S.until((x) => cardOf(x, be)?.mustReview, 10000, "S sees must review");
    const mr = notices(s, be).find((n) => n.kind === "must-review");
    check(mr.source.includes("Decision by Rae"), `phase 3: the must-review notice names its decision ("${mr.source}")`);
    await S.click("view-map");
    check(await S.exists(`badge-must-${be}`), "phase 3: the branch shows a must-review badge on the map");
    await snap(S, `badge-must-${be}`, "must-review-map.png");
    await S.click("view-for-you");
    check(await S.exists(`fy-notices-${be}`), "phase 3: For you shows the new-notice count with must review");
    await select(S, be);
    await snap(S, "inbox", "must-review-inbox.png");
    check((await S.exists(`notice-${mr.id}`)) && !(await S.exists(`notice-skip-${mr.id}`)), "must-review gate: the inbox offers no Skip on a must-review notice");
    check(await S.exists("done-blocked"), "must-review gate: the branch's Mark done is blocked and says why");
    await snap(S, "done-blocked", "must-review-done-blocked.png");
    await S.click("mark-done");
    s = await S.state();
    check(s.finishing !== be && cardOf(s, be).status !== "Done" && notices(s, be).find((n) => n.id === mr.id).state === "new", "must-review gate: Mark done does nothing while the notice waits");
    await S.click("view-map");
    check(await S.exists(`badge-must-${be}`), "must-review gate: the must-review badge stays until the notice is pulled");
    s = await S.until((x) => x.decisions.some((d) => d.id === d1.id), 10000, "S has the decision");
    await S.click("view-decisions");
    check((await S.exists(`decision-${d1.id}`)) && s.decisions.find((d) => d.id === d1.id).byName === "Rae" && s.decisions.find((d) => d.id === d1.id).why === d1.why, "phase 3: the decision log shows who decided and why, in both apps");
    await R.click("view-decisions");
    check(await R.exists(`decision-${d1.id}`), "phase 3: the decision log shows the decision in the deciding app too");

    console.log("scenario 13: a room-made contract proposal from a source change");
    tree.addField(quotesApi, "POST /quotes", "currency", "request");
    await R.click("view-context");
    await R.click(`map-refresh-${mapId}`);
    r = await R.until((x) => itemOf(x, quotesApi).editedAt === tree.get(quotesApi).editedAt && !x.contextMaps.busy[mapId], 10 * 60000, "refresh after the field change");
    r = await R.until((x) => (x.proposals ?? []).some((p) => p.by === "room" && p.state === "open"), 15000, "room-made proposal");
    const roomProp = r.proposals.find((p) => p.by === "room" && p.state === "open");
    check(roomProp.to === root && roomProp.added.includes("POST /quotes > currency"), `phase 3: a source change makes an open proposal on the root card (added ${JSON.stringify(roomProp.added)})`);
    jobThreads = r.contextMaps.jobThreads;
    await S.click("view-map");
    await select(S, root);
    check((await S.exists(`proposal-${roomProp.id}`)) && (await S.exists(`proposal-added-${roomProp.id}`)), "phase 3: the room-made proposal shows in the discussion with the added name");
    // Sol (board owner) starts to approve; Rae (the parent's creator) decides first. Sol's click then meets the room's refusal.
    await S.click(`proposal-approve-${roomProp.id}`);
    await S.type("in-why", "Matches the earlier decision");
    await select(R, root);
    await R.click(`proposal-approve-${roomProp.id}`);
    await R.type("in-why", "Same change as the approved proposal");
    await R.click(`proposal-resolve-${roomProp.id}`);
    s = await S.until((x) => propOf(x, roomProp.id)?.state === "approved", 10000, "S sees it approved");
    await S.click(`proposal-resolve-${roomProp.id}`);
    s = await S.until((x) => x.lastRefused?.op === "proposal.resolve", 10000, "refused toast");
    check(s.lastRefused.reason === "proposal is not open" && s.toast === "The board refused that: proposal is not open", `phase 3: a decision someone else already made comes back as the board's refusal toast ("${s.toast}")`);
    r = await R.until((x) => notices(x, fe).filter((n) => n.kind === "must-review").length === 2 && notices(x, be).filter((n) => n.kind === "must-review").length === 2, 10000, "second must review");
    check([docs, research, root].every((id) => !notices(r, id).some((n) => n.kind === "must-review")), "phase 3: approving the room-made proposal sends must review to the branches whose scope holds the page");

    console.log("scenario 13: must review blocks done until the builder pulls it");
    await select(R, fe);
    check((await R.exists("done-blocked")) && cardOf(r, fe).mustReview, "must-review gate: Rae's branch with two new must-review notices cannot be marked done");
    for (const n of notices(r, fe).filter((x) => x.kind === "must-review")) {
      check(!(await R.exists(`notice-skip-${n.id}`)), `must-review gate: no Skip on must-review notice ${n.id}`);
      await R.click(`notice-pull-${n.id}`);
      await R.until((x) => notices(x, fe).find((y) => y.id === n.id)?.state === "pulled", 30000, "must review pulled");
      if (cardOf(await R.state(), fe).mustReview) check(await R.exists("done-blocked"), "must-review gate: still blocked while one must-review notice waits");
    }
    r = await R.until((x) => !cardOf(x, fe).mustReview, 10000, "no must review waits");
    check((await threadText(dataR, feThread)).includes("Must review from the board"), "must-review gate: Pull sends the must-review notice into the branch's thread");
    check(!(await R.exists("done-blocked")), "must-review gate: once pulled, the reason goes");
    await R.click("mark-done");
    await R.until((x) => x.finishing === fe, 5000, "Mark done opens once the notices are pulled");
    await R.click("done-cancel");
    check(true, "must-review gate: Mark done opens once every must-review notice is pulled");

    console.log("scenario 13: a decision logged by hand");
    await S.click("view-decisions");
    await S.click("decision-new");
    await S.type("in-decision-text", "Amounts stay in cents");
    await S.type("in-decision-why", "Agreed in the Tuesday planning meeting");
    await S.click("decision-save");
    r = await R.until((x) => (x.decisions ?? []).some((d) => d.text === "Amounts stay in cents"), 10000, "R sees the logged decision");
    const logged = r.decisions.find((d) => d.text === "Amounts stay in cents");
    s = await S.until((x) => x.decisions.some((d) => d.id === logged.id), 10000, "S sees it");
    check(logged.outcome === "logged" && logged.byName === "Sol" && logged.why === "Agreed in the Tuesday planning meeting" && r.decisions[0].id === logged.id && s.decisions[0].id === logged.id, "phase 3: a hand-logged decision shows first in the log for both members");
    await R.click("view-decisions");
    await snap(R, null, "decision-log.png");

    console.log("scenario 13: the app's MCP server for threads");
    const srv = r.contextMaps.pullServer;
    const names = (await rpc(srv, "tools/list", {})).body?.result?.tools?.map((t) => t.name) ?? [];
    check(["list_notices", "list_decisions", "send_proposal"].every((n) => names.includes(n)), `pull server: tools/list has the new tools (${names.join(", ")})`);
    const out = await callTool(srv, "send_proposal", { cardId: fe, change: "Drop the claims link", reason: "Claims moved", targetKind: "contract", targetId: "POST /claims" });
    check(out?.structuredContent?.state === "bounced" && out.structuredContent.check.startsWith("out of scope"), `pull server: send_proposal out of scope returns bounced with the reason (${JSON.stringify(out?.structuredContent)})`);
    const ok = await callTool(srv, "send_proposal", { cardId: fe, change: "Show the rating factors on the form", reason: "Brokers asked for it", targetKind: "page", targetId: `${mapId}/${rating}` });
    check(ok?.structuredContent?.state === "open", `pull server: send_proposal in scope returns open (${JSON.stringify(ok?.structuredContent)})`);
    r = await R.until((x) => propOf(x, ok.structuredContent.id)?.state === "open", 10000, "MCP proposal on the board");
    await select(R, root);
    check(await R.exists(`proposal-${ok.structuredContent.id}`), "pull server: the proposal appears on the parent card like one from the panel");
    const notDriven = await callTool(srv, "send_proposal", { cardId: be, change: "x", reason: "y", targetKind: "contract", targetId: "POST /quotes" });
    check(notDriven?.isError === true && /cards you drive/.test(notDriven.content?.[0]?.text), "pull server: send_proposal refuses a card this member does not drive");
    r = await R.state();
    const ln = (await callTool(srv, "list_notices", { cardId: fe }))?.structuredContent?.notices ?? [];
    check(ln.length > 0 && JSON.stringify(ln.map((n) => [n.id, n.state, n.source])) === JSON.stringify(notices(r, fe).map((n) => [n.id, n.state, n.source])), `pull server: list_notices returns what the card's inbox shows (${ln.length})`);
    const ld = (await callTool(srv, "list_decisions", {}))?.structuredContent?.decisions ?? [];
    check(ld.length === 3 && JSON.stringify(ld.map((d) => [d.id, d.why, d.byName])) === JSON.stringify(r.decisions.map((d) => [d.id, d.why, d.byName])), `pull server: list_decisions returns the decision log (${ld.length})`);

    console.log("scenario 13: a branch done with no PR, with a result link");
    await select(R, research);
    await R.click("ctx-add-btn");
    await R.click("ctx-menu-drive");
    await R.until((x) => x.contextForm, 5000, "link form");
    await R.type("in-context-url", "https://github.com/acme/quote-engines-comparison");
    await R.click("ctx-form-submit");
    r = await R.until((x) => x.contexts.some((c) => c.url === "https://github.com/acme/quote-engines-comparison"), 10000, "result link on the card");
    const resultCtx = r.contexts.find((c) => c.url === "https://github.com/acme/quote-engines-comparison");
    // The app reads the link with a helper thread; let it finish so the helper is archived before the apps stop.
    await R.until((x) => !x.contexts.find((c) => c.id === resultCtx.id)?.agentFetching, 180000, "link read finished");
    await R.click("mark-done");
    await R.until((x) => x.finishing === research, 5000, "finish step");
    await R.click(`finish-result-${resultCtx.id}`);
    r = await R.until((x) => x.finishResults.includes(resultCtx.id), 5000, "result ticked");
    await R.type("in-summary", "Compared three quote engines; we keep the in-house one");
    await snap(R, "finish-results", "finish-results.png");
    await R.click("done-confirm");
    r = await R.until((x) => cardOf(x, research)?.status === "Done" && notices(x, root).some((n) => n.kind === "report"), 10000, "research done, report on the parent");
    const report = notices(r, root).find((n) => n.kind === "report");
    check(
      report.text.includes("Compared three quote engines; we keep the in-house one") && report.text.includes("https://github.com/acme/quote-engines-comparison") && !report.text.includes("Pull request"),
      `no PR: a branch closes as done with a summary and a ticked result link, no PR needed ("${report.text.replace(/\n/g, " / ")}")`,
    );
    s = await S.until((x) => notices(x, root).some((n) => n.id === report.id), 10000, "S sees the report");
    check(true, "no PR: the parent's inbox report holds the summary and the result link for every member");
  }

  // ---- Scenario 14 (import from T3 Code): the offer, the import sheet, import to a new board, sync, an archived chat. ----
  // Ivy (I) has T3 Code with the owner's real chats. The test imports only the chats it launches here (titles carry the
  // run tag), never prints chat titles, and takes screenshots only with the sheet filtered to the tag. June (J) joins
  // without T3 Code.
  if (runs(14)) {
    const IMPORT_SHOTS = process.env.IMPORT_SHOTS_DIR;
    const dataI = path.join(tmp, "importer");
    const dataJ = path.join(tmp, "importer-mate");
    extraDirs.push(dataI, dataJ);
    const I = new App("I", dataI, { COLLABCORE_ROOM_URL: roomUrl });
    const J = new App("J", dataJ, { COLLABCORE_ROOM_URL: roomUrl, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
    apps.push(I, J);
    // Captures the window as it is: no resize, no activation.
    const shot = async (file) => {
      if (!IMPORT_SHOTS) return;
      mkdirSync(IMPORT_SHOTS, { recursive: true });
      await sleep(800);
      I.capture(IMPORT_SHOTS, file);
      console.log(`  shot ${path.join(IMPORT_SHOTS, file)}`);
    };
    const imp = (s) => s.import;
    const tag = `Import check ${TAG}`;
    const pickNoProject = async () => {
      let x = await I.until((s) => imp(s).open && imp(s).projects.some((p) => p.title === "No project"), 20000, "sheet lists projects");
      if (imp(x).step === 2) {
        await I.click("imp-back");
        x = await I.until((s) => imp(s).step === 1, 5000, "step one");
      }
      await I.click(`imp-project-${imp(x).projects.findIndex((p) => p.title === "No project")}`);
      await I.click("imp-next");
      await I.until((s) => imp(s).step === 2, 5000, "step two");
      await I.type("imp-search", tag);
    };
    I.start();
    console.log("scenario 14: the offer on the Boards screen");
    await I.until((s) => s.screen === "name", 20000, "first run");
    await I.type("in-name", "Ivy");
    await I.click("continue");
    let i = await I.until((s) => s.screen === "pick" && imp(s).offer?.kind === "connect", 20000, "offer to connect T3 Code first");
    check((await I.exists("import-offer-go")) && (await I.exists("import-open")), "import: before T3 Code is connected, the Boards screen offers to bring chats in, and has Import from T3 Code");
    await I.click("import-offer-go");
    await I.until((s) => s.t3 === "awaiting-approval" && s.webview?.shown && s.webview.current?.startsWith(`${T3_ORIGIN}/connect-agent`), 30000, "approval page");
    await I.webClick("Supervised");
    await waitFor(async () => (await I.cmd("web-find Supervised")).checked, 10000, "I: Supervised chosen");
    await I.webClick("Approve", true);
    i = await I.until((s) => s.t3 === "connected" && imp(s).open && imp(s).listed, 60000, "the sheet opens after connect");
    check(imp(i).projects.length > 0, `import: Import leads through the connect step, then opens the sheet (real T3 Code: ${imp(i).projects.length} projects with chats, ${imp(i).chatCount} chats, listed in ${imp(i).listMs} ms)`);

    const token = JSON.parse(readFileSync(path.join(dataI, "auth.json"), "utf8")).tokens.access_token;
    const noProject = (await mcp(token, "t3_project_list", { limit: 100 }))?.result?.structuredContent?.projects?.find((p) => p.title === "No project" && !p.archivedAt);
    if (!noProject) throw new Error("T3 Code has no project named No project");
    const [instanceId, model] = MODEL.split("/");
    const launch = async (n) => {
      const r = await mcp(token, "t3_thread_launch", { projectId: noProject.id, title: `${tag} ${n}`, message: "Reply with the single word OK.", modelSelection: { instanceId, model }, clientRequestId: `collabcore-e2e-import-${TAG}-${n}` });
      const id = r?.result?.structuredContent?.threadId;
      if (!id) throw new Error(`launching test chat ${n} failed (${r?.result?.isError ? "tool error" : "no thread id"})`);
      extraThreadsToArchive.push({ dataDir: dataI, threadId: id });
      return id;
    };
    const before = imp(i).unplaced;
    const ours = [await launch(1), await launch(2)];
    await I.click("imp-cancel");
    i = await I.until((s) => !imp(s).open && imp(s).offer?.kind === "count" && imp(s).offer.count >= before + 2, 30000, "the offer counts the new chats");
    check((await I.exists("import-offer-text")) && (await I.exists("import-offer-later")), `import: connected, the offer asks "You have N chats in T3 Code. Bring them into CollabCore?" (N = ${imp(i).offer.count})`);
    await shot("offer.png");
    await I.click("import-offer-later");
    i = await I.until((s) => imp(s).offer === null && imp(s).notNow, 5000, "offer hidden");
    check(!(await I.exists("import-offer")) && (await I.exists("import-open")), "import: Not now hides the offer; the Import from T3 Code button stays");

    console.log("scenario 14: the import sheet");
    await I.click("import-open");
    await pickNoProject();
    i = await I.until((s) => imp(s).chats.length === 2 && imp(s).willImport === 2, 15000, "filtered to the test's chats");
    const titles = Object.fromEntries(imp(i).chats.map((c) => [c.id, c.title]));
    check(
      imp(i).chats.every((c) => ours.includes(c.id) && c.ticked && !c.on && c.title.startsWith(tag)) && imp(i).dest === "new",
      "import: the sheet lists projects; filtered by the run tag, step two shows exactly the test's 2 chats, ticked, going to a new board",
    );
    await shot("sheet-filtered.png");
    await I.click("imp-go");
    i = await I.until((s) => s.screen === "board" && s.live && !imp(s).open && s.boardProject === "No project" && ours.every((id) => s.cards.some((c) => c.threadId === id)), 60000, "imported to a new board");
    check(
      i.board === "No project" && i.boardOwner === "Ivy" && i.cards.length === 2 && i.cards.every((c) => titles[c.threadId] === c.title && c.owner === "Ivy" && /^t3code:\/\/threads\//.test(c.link ?? "")),
      "import: a new board named after the project, project set, one attached card per chat with the chat's title, owned by Ivy",
    );
    i = await I.until((s) => s.cards.length === 2 && s.cards.every((c) => c.status !== "Not started"), 60000, "facts on the imported cards");
    check(true, `import: the bridge fills facts on the imported cards (${i.cards.map((c) => c.status).join(", ")})`);
    await I.click("view-map");
    await shot("imported-board.png");
    const first = i.cards.find((c) => c.threadId === ours[0]);
    await I.click(`rail-${first.id}`);
    i = await I.until((s) => s.selected === first.id && s.webview?.shown, 30000, "thread view shown");
    check(await I.exists("thread-view"), "import: opening an imported card shows its thread view");

    console.log("scenario 14: import again");
    const boardRoom = i.savedRooms.find((r) => r.name === "No project");
    await I.click("switch-boards");
    await I.until((s) => s.screen === "pick", 5000, "back on Boards");
    await I.click("import-open");
    await pickNoProject();
    i = await I.until((s) => imp(s).chats.length === 2 && imp(s).chats.every((c) => c.on === "No project" && !c.ticked) && imp(s).willImport === 0, 15000, "chats marked already on");
    await I.click("imp-go");
    await sleep(1500);
    i = await I.state();
    check(imp(i).progress === null && imp(i).willImport === 0, 'import: running import again offers nothing; both chats read "Already on No project"');
    await I.click("imp-cancel");
    await I.click(`saved-board-${boardRoom.id}`);
    i = await I.until((s) => s.screen === "board" && s.live && s.cards.length === 2, 20000, "board open again");
    await sleep(2000);
    i = await I.state();
    check(i.cards.length === 2, "import: the board still holds one card per chat, no duplicates");

    console.log("scenario 14: a teammate joins");
    await I.click("share-link");
    const link = (await I.state()).clipboard;
    J.start();
    await J.until((s) => s.screen === "name", 20000, "first run");
    await J.type("in-name", "June");
    await J.click("continue");
    await J.until((s) => s.screen === "pick", 5000, "pick a board");
    await J.type("in-link", link);
    await J.click("join-board");
    let j = await J.until((s) => s.screen === "board" && s.live && ours.every((id) => s.cards.some((c) => c.threadId === id && c.title === titles[id] && c.status !== "Not started")), 20000, "June sees the cards");
    check(j.cards.length === 2, `import: a teammate who joins sees the imported cards with titles and status (${j.cards.map((c) => c.status).join(", ")})`);

    console.log("scenario 14: sync");
    const third = await launch(3);
    // Other runs' chats may land in "No project" too: judge only the chats this run created (by thread id and run tag).
    const oursNew = (s) => imp(s).syncNewIds.filter((id) => id === third || ours.includes(id));
    i = await I.until((s) => oursNew(s).join() === third, 30000, "the new chat counted");
    check((await I.exists("imp-sync-line")) && (await I.exists("imp-sync")), `import: the board shows "${imp(i).syncNew} new chat(s) in T3 Code" (this run's new chat among them) and Sync with T3 Code`);
    await shot("sync-line.png");
    await I.click("imp-sync");
    await I.type("imp-search", tag);
    i = await I.until((s) => imp(s).open && imp(s).sync && imp(s).chats.length === 3 && imp(s).willImport === 1, 15000, "sync sheet");
    check(
      imp(i).chats.filter((c) => c.ticked).map((c) => c.id).join() === third && imp(i).chats.filter((c) => c.on === "No project").length === 2,
      "import: Sync opens the sheet with only the new chat ticked; the others read Already on",
    );
    await I.click("imp-go");
    i = await I.until((s) => !imp(s).open && s.cards.length === 3 && s.cards.some((c) => c.threadId === third), 30000, "synced");
    i = await I.until((s) => oursNew(s).length === 0, 10000, "this run's chats no longer new");
    const others = imp(i).syncNew;
    check(
      others > 0 || !(await I.exists("imp-sync-line")),
      `import: Sync brings in only the new chat; it is no longer counted as new${others > 0 ? ` (the line stays for ${others} chat(s) other runs made)` : ", and the new-chats line goes away"}`,
    );

    console.log("scenario 14: an archived chat");
    const archived = await mcp(token, "t3_thread_organize", { threadId: ours[1], action: "archive" });
    if (archived?.result?.isError) throw new Error("archiving the test chat failed");
    i = await I.until((s) => s.cards.find((c) => c.threadId === ours[1])?.t3Gone === "archived", 30000, "archived shown");
    const gone = i.cards.find((c) => c.threadId === ours[1]);
    await I.click("view-map");
    check((await I.exists(`card-gone-${gone.id}`)) && i.cards.length === 3, 'import: a card whose chat was archived in T3 Code says "Archived in T3 Code" and stays on the board');
  }

  // ---- Scenario 15 (CollabCore phase 4, first half): a Figma map with frame images, and the Screens view with regions. ----
  if (runs(15)) {
    figmaMcp15 = await startFakeMcpServer({ mode: "figma" });
    const fig = figmaMcp15.control.figma;
    const stats = figmaMcp15.control.stats;
    const shots = SHOTS ? path.join(SHOTS, "phase4a") : null;
    const dataL = path.join(tmp, "p4-lea");
    const dataM = path.join(tmp, "p4-max");
    extraDirs.push(dataL, dataM);
    const L = new App("L", dataL, { COLLABCORE_ROOM_URL: roomUrl, COLLABCORE_MCP_FIGMA_URL: figmaMcp15.url });
    const M = new App("M", dataM, { COLLABCORE_ROOM_URL: roomUrl, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
    apps.push(L, M);
    L.start();
    M.start();
    const sha = (b) => createHash("sha256").update(b).digest("hex");
    const rpc = async (server, method, params) => {
      const res = await fetch(server.url, { method: "POST", headers: { "Content-Type": "application/json", Authorization: `Bearer ${server.token}` }, body: JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }) });
      return res.status === 200 ? await res.json() : null;
    };
    const cardOf = (s, id) => s.cards.find((c) => c.id === id);
    const notices = (s, id) => cardOf(s, id)?.notices ?? [];
    const propOf = (s, id) => (s.proposals ?? []).find((p) => p.id === id);
    const figMap = (s) => s.contextMaps.maps.find((m) => m.source === "Figma");
    const itemOf = (s, id) => figMap(s)?.items.find((i) => i.id === id);
    const regionOf = (s, id) => s.screens.regions.find((r) => r.id === id);
    const frameOf = (s, key) => s.screens.frames.find((f) => `${f.mapId}/${f.id}` === key);
    const select = async (app, id) => {
      await app.click(`rail-${id}`);
      await app.until((s) => s.selected === id, 5000, `${id} selected`);
    };
    const snap = async (app, id, file) => {
      if (id) await app.reveal(id);
      await app.snapTo(shots, file);
    };
    const T3_ATTACH = path.join(os.homedir(), ".t3/userdata/attachments");
    // Only files that T3 Code stored for our own helper thread (their names start with the thread id).
    const attachedTo = (threadId) => {
      const slug = threadId.toLowerCase().replace(/[^a-z0-9]+/g, "-");
      return readdirSync(T3_ATTACH)
        .filter((f) => f.startsWith(`${threadId}-`) || f.startsWith(`${slug}-`))
        .map((f) => sha(readFileSync(path.join(T3_ATTACH, f))));
    };
    const lToken = () => JSON.parse(readFileSync(path.join(dataL, "auth.json"), "utf8")).tokens.access_token;
    const provedArchived = async (ids) => {
      for (const id of ids) {
        const r = await mcp(lToken(), "t3_thread_read", { threadId: id, limit: 1 });
        const t = r?.result?.structuredContent?.thread;
        if (!t || t.archived !== true) return `${id}: ${JSON.stringify(t ? { archived: t.archived, status: t.status } : r?.result ?? r)}`;
      }
      return null;
    };
    // Drag a rectangle on the frame image: fractions of the image, through the automation drag command.
    const drawRegion = async (app, [x0, y0, x1, y1]) => {
      const s = await app.until((x) => x.screens.imageRect, 10000, "image on the canvas");
      const [ix, iy, iw, ih] = s.screens.imageRect;
      const n = s.screens.regions.length;
      await app.cmd(`drag ${ix + x0 * iw} ${iy + y0 * ih} ${ix + x1 * iw} ${iy + y1 * ih}`);
      const t = await app.until((x) => x.screens.regions.length === n + 1 && x.screens.editor, 10000, "region drawn");
      return t.screens.editor.id;
    };
    const editRegion = async (app, { label, card, endpoints = [], suggestion = false }) => {
      await app.type("in-region-label", label);
      await app.click("region-card-pick");
      await app.click(`region-card-${card}`);
      for (const e of endpoints) {
        await app.type("in-region-endpoint", e);
        await app.click("region-ep-add");
      }
      if (suggestion) {
        await app.click("in-region-endpoint");
        await app.click("region-ep-sug-0");
      }
    };
    const pickFrame = async (app, mapId, frameId) => {
      await app.click(`screen-frame-${mapId}-${frameId}`);
      try {
        return await app.until((x) => x.screens.frame === `${mapId}/${frameId}` && x.screens.imageRect, 10000, `frame ${frameId} on the canvas`);
      } catch (e) {
        const s = await app.state();
        const row = await app.cmd(`bounds screen-frame-${mapId}-${frameId}`);
        const side = await app.cmd(`bounds screen-side`);
        console.log(`pickFrame debug: view=${s.view} frame=${s.screens.frame} rect=${JSON.stringify(s.screens.imageRect)} frames=${JSON.stringify(s.screens.frames.map((f) => [f.id, f.removed, f.hasImage]))} row=${JSON.stringify(row)} side=${JSON.stringify(side)}`);
        throw e;
      }
    };

    console.log("scenario 15 setup: Lea owns a stored board, connects T3 Code and Figma; Max joins");
    await L.until((s) => s.screen === "name", 20000, "first run");
    await L.type("in-name", "Lea");
    await L.click("continue");
    await L.until((s) => s.screen === "pick", 5000, "pick a board");
    await L.type("in-board", `Phase 4 board ${TAG}`);
    await L.click("sharing-opt-stored");
    await L.until((s) => s.createSharingMode === "stored", 5000, "stored sharing picked");
    await L.click("create-board");
    await L.until((x) => x.screen === "board" && x.live && x.sharingMode === "stored", 20000, "stored board open");
    await L.click("share-link");
    const boardLink = (await L.state()).clipboard;
    await M.until((x) => x.screen === "name", 20000, "first run");
    await M.type("in-name", "Max");
    await M.click("continue");
    await M.until((x) => x.screen === "pick", 5000, "pick a board");
    await M.type("in-link", boardLink);
    await M.click("join-board");
    let m = await M.until((x) => x.screen === "board" && x.live, 20000, "Max joined");
    const maxId = m.me.id;
    let l = await connectT3(L);
    await L.until((x) => x.online.includes("Max") && x.boardOwner === "Lea", 10000, "Max online, Lea owns the board");
    await L.click("view-context");
    await L.click("board-ctx-add");
    await L.until((x) => x.contextMenu, 5000, "context menu");
    await L.click("ctx-menu-figma");
    await L.until((x) => x.sourceConnect?.stage === "signing-in" && x.webview?.current?.startsWith(`${figmaMcp15.origin}/authorize`), 20000, "Figma sign-in page");
    await L.webClick("Approve access", false, "source-connect-view");
    l = await L.until((x) => x.connectedSources?.includes("figma") && !x.sourceConnect, 20000, "Figma connected");
    if (l.contextPicker) await L.click("ctx-picker-cancel");
    if ((await L.state()).contextForm) await L.click("ctx-form-cancel");

    console.log("scenario 15: a Figma file becomes a frame map");
    stats.frameReads = {};
    stats.imageRequests = 0;
    await L.click("map-add");
    await L.until((x) => x.contextMaps.formOpen, 5000, "map form");
    await L.type("in-map-url", fig.fileUrl);
    await L.click("map-build");
    // Read the helper thread while it runs, before the app archives it.
    const running = (await L.until((x) => x.contextMaps.jobThreads.length > 0, 60000, "helper thread started")).contextMaps.jobThreads[0];
    const liveItems = await waitFor(async () => {
      const items = (await mcp(lToken(), "t3_thread_read", { threadId: running, limit: 20, maxCharsPerItem: 20000 }))?.result?.structuredContent?.items ?? [];
      return items.some((i) => i.type === "user_message") ? items : null;
    }, 60000, "helper thread message");
    l = await L.until((x) => (figMap(x)?.items.length === 4 && Object.keys(x.contextMaps.busy).length === 0) || Object.keys(x.contextMaps.errors).length > 0, 10 * 60000, "frame map built");
    check(Object.keys(l.contextMaps.errors).length === 0 && figMap(l).items.length === 4, `phase 4: the Figma file became a map of 4 frames (${JSON.stringify(l.contextMaps.errors)})`);
    const mapId = figMap(l).id;
    const ids = ["1:10", "1:11", "1:12", "1:13"];
    check(figMap(l).items.every((i) => i.kind === "frame" && i.editedAt === String(fig.version)) && figMap(l).title === fig.name, "phase 4: each item is a frame, stamped with the file version, under the file's name");
    check(ids.every((id) => stats.frameReads[id] === 2) && stats.imageRequests === 4, `phase 4: plain code read each frame's node data and image once (${JSON.stringify(stats.frameReads)}, ${stats.imageRequests} images)`);
    check(ids.every((id) => itemOf(l, id).hash === sha(fig.imagePng(id)) && itemOf(l, id).contentId), "phase 4: each frame keeps its image hash, and the image is in the board's content store");
    check(ids.every((id) => itemOf(l, id).summary.length > 10), "phase 4: every frame has a description");
    check(ids.every((id) => JSON.stringify(itemOf(l, id).contracts) === JSON.stringify(fig.contractsOf(id))), `phase 4: the contract names are one entry per input control (${JSON.stringify(itemOf(l, "1:10").contracts)}, ${JSON.stringify(itemOf(l, "1:12").contracts)})`);
    check(ids.every((id) => itemOf(l, id).ingested.model === MODEL.split("/")[1] && itemOf(l, id).ingested.by === l.me.id), "phase 4: provenance names Lea and the small model");
    let jobThreads = [...l.contextMaps.jobThreads];
    check(jobThreads.length === 1 && l.contextMaps.jobsStarted === 1, `phase 4: one helper thread described the 4 frames (${jobThreads.length})`);
    const attached = attachedTo(jobThreads[0]);
    check(ids.every((id) => attached.includes(sha(fig.imagePng(id)))), `phase 4: T3 Code holds the 4 frame images as attachments of the helper thread (${attached.length} files)`);
    const firstMsg = liveItems.find((i) => i.type === "user_message")?.text ?? "";
    check(running === jobThreads[0] && /"image": 4/.test(firstMsg) && /"nodeData"/.test(firstMsg) && /Vehicle year/.test(firstMsg), `phase 4: read before archive, the helper thread's message numbers the 4 attached images and carries the node data inline (${firstMsg.length} chars${/"image": 4/.test(firstMsg) ? "" : ", no image 4"}${/"nodeData"/.test(firstMsg) ? "" : ", no nodeData"})`);
    let archivedErr = await waitFor(async () => ((await provedArchived(jobThreads)) === null ? "ok" : null), 30000, "helper threads archived").catch(async () => provedArchived(jobThreads));
    check(archivedErr === "ok", `phase 4: the helper thread is archived (${archivedErr})`);
    await L.reveal(`map-${mapId}`);
    await snap(L, `map-${mapId}`, "figma-frame-list.png");

    console.log("scenario 15: Max sees the frames and their images");
    await M.click("view-screens");
    m = await M.until((x) => x.screens.frames.length === 4 && x.screens.frames.every((f) => f.hasImage), 30000, "Max has the images");
    check(m.screens.frames.every((f) => f.imageSha === f.hash), "phase 4: Max downloaded and decrypted every frame image, and each matches its hash");

    console.log("scenario 15: branches and regions");
    const root = await newCard(L, "Quote app", "Ship the quote app");
    const quote = await newCard(L, "Quotation", "Build the quotation box", { parent: root, assignee: maxId });
    const under = await newCard(L, "Underwriting", "Build the underwriting panel", { parent: root });
    const header = await newCard(L, "Vehicle header", "Build the header of the vehicle step", { parent: root });
    await L.click("view-screens");
    await pickFrame(L, mapId, "1:10");
    const quoteRegion = await drawRegion(L, [0.08, 0.3, 0.92, 0.6]);
    await editRegion(L, { label: "Quotation", card: quote, endpoints: ["POST /quotes"], suggestion: true });
    l = await L.state();
    check(l.screens.editor.endpoints.length === 2 && l.screens.editor.endpoints[0] === "POST /quotes", `phase 4: the editor suggests contract names from the board's maps (${JSON.stringify(l.screens.editor.endpoints)})`);
    await snap(L, "region-editor", "region-editor.png");
    await L.click("region-save");
    l = await L.until((x) => regionOf(x, quoteRegion)?.cardId === quote && regionOf(x, quoteRegion).label === "Quotation" && cardOf(x, quote)?.sources.includes(`${mapId}/1:10`), 10000, "quotation region saved");
    const quoteEndpoints = regionOf(l, quoteRegion).endpoints;
    await L.click("region-scope-endpoints");
    l = await L.until((x) => quoteEndpoints.every((e) => cardOf(x, quote)?.endpoints.includes(e)), 10000, "endpoints in scope");
    check(true, "phase 4: linking a region puts the region and its frame in the branch scope, and its endpoints go to the scope on request");
    // Lane 2: a second branch with a region on the same frame, at the top, away from the Continue button.
    const headerRegion = await drawRegion(L, [0.05, 0.02, 0.95, 0.12]);
    await editRegion(L, { label: "Header", card: header });
    await L.click("region-save");
    await L.until((x) => regionOf(x, headerRegion)?.cardId === header && cardOf(x, header)?.sources.includes(`${mapId}/1:10`), 10000, "header region saved");
    await pickFrame(L, mapId, "1:11");
    const underRegion = await drawRegion(L, [0.1, 0.45, 0.9, 0.8]);
    await editRegion(L, { label: "Underwriting", card: under, endpoints: ["POST /underwriting"] });
    await L.click("region-save");
    await L.until((x) => regionOf(x, underRegion)?.cardId === under && cardOf(x, under)?.sources.includes(`${mapId}/1:11`), 10000, "underwriting region saved");
    await pickFrame(L, mapId, "1:13");
    const payRegion = await drawRegion(L, [0.1, 0.2, 0.9, 0.5]);
    await L.type("in-region-label", "Card entry");
    await L.click("region-save");
    l = await L.until((x) => regionOf(x, payRegion)?.label === "Card entry", 10000, "payment region saved");
    m = await M.until((x) => regionOf(x, quoteRegion)?.cardId === quote && regionOf(x, underRegion)?.cardId === under, 10000, "Max sees the regions");
    check(
      [l, m].every((s) => regionOf(s, quoteRegion).status === "Not started" && regionOf(s, quoteRegion).assignee === "Max" && regionOf(s, underRegion).assignee === "Lea" && /^#[0-9a-f]{6}$/.test(regionOf(s, quoteRegion).color)),
      "phase 4: both members see both regions with label, status colour and word, and assignee",
    );
    check(!regionOf(m, quoteRegion).canEdit && regionOf(l, quoteRegion).canEdit && !m.screens.canDraw, "phase 4: only the board owner (or the root card's creator) can draw and edit regions");

    console.log("scenario 15: clicking a region opens its branch");
    await pickFrame(M, mapId, "1:10");
    await M.click(`region-${quoteRegion}`);
    m = await M.until((x) => x.selected === quote, 5000, "Max opened his branch");
    check(m.screens.selectedRegion === quoteRegion && (await M.exists("region-editor")), "phase 4: clicking the quotation region selects Max's branch and opens it");
    check(m.selectedLaunchPreview.includes('Region "Quotation" on frame "Vehicle details"') && m.selectedLaunchPreview.includes("POST /quotes") && m.selectedLaunchPreview.includes("get_frame"), "phase 4: the branch's launch message names the frame, the region, the endpoints and how to get the image");
    await pickFrame(L, mapId, "1:11");
    await L.click(`region-${underRegion}`);
    await L.until((x) => x.selected === under, 5000, "Lea opened the underwriting branch");
    await L.click("region-close");

    console.log("scenario 15: a rounder button is a heads-up to the quotation branch only");
    const ingestedAt = Object.fromEntries(figMap(l).items.map((i) => [i.id, i.ingested.at]));
    const props0 = (l.proposals ?? []).length;
    fig.bumpVisualOnly("1:10");
    await L.click("view-context");
    await L.click(`map-refresh-${mapId}`);
    l = await L.until((x) => itemOf(x, "1:10")?.editedAt === String(fig.version) && !x.contextMaps.busy[mapId], 5 * 60000, "visual refresh");
    check(l.contextMaps.jobsStarted === 2, `phase 4: one helper thread re-described only the changed frame (${l.contextMaps.jobsStarted - 1})`);
    check(figMap(l).items.filter((i) => i.ingested.at !== ingestedAt[i.id]).map((i) => i.id).join() === "1:10", "phase 4: only the changed frame was re-described");
    check(JSON.stringify(itemOf(l, "1:10").contracts) === JSON.stringify(fig.contractsOf("1:10")), "phase 4: the visual change kept the same contract names");
    l = await L.until((x) => notices(x, quote).some((n) => n.kind === "heads-up"), 15000, "heads-up on quotation");
    check(notices(l, under).length === 0 && notices(l, root).length === 0 && (l.proposals ?? []).length === props0, "phase 4: the visual change is a heads-up to the quotation branch only; no proposal");
    const ctaRect = [24 / 390, 380 / 844, 342 / 390, 56 / 844].map((v) => Math.round(v * 10000) / 10000);
    await sleep(1000);
    l = await L.state();
    check(
      JSON.stringify(itemOf(l, "1:10").changed) === JSON.stringify([ctaRect]) && notices(l, header).length === 0,
      `region routing: the frame edit carries the changed button's bounds (${JSON.stringify(itemOf(l, "1:10").changed)}), so the header branch, whose region on the same frame misses the button, gets no heads-up`,
    );
    m = await M.until((x) => cardOf(x, quote)?.newNotices === 1, 10000, "Max sees the heads-up");
    await select(M, quote);
    m = await M.until((x) => frameOf(x, `${mapId}/1:10`)?.hasImage, 20000, "Max has the changed Vehicle details image");
    check(true, "phase 4: Max downloads the new image of a changed frame");
    await snap(M, "inbox", "inbox-heads-up-visual.png");

    console.log("scenario 15: two new inputs are a contract proposal on the parent");
    fig.bumpAddInputs("1:11", ["input: Employer name", "select: Marital status"]);
    await L.click(`map-refresh-${mapId}`);
    l = await L.until((x) => (x.proposals ?? []).some((p) => p.by === "room" && p.target?.id === `${mapId}/1:11`) && !x.contextMaps.busy[mapId], 5 * 60000, "room-made proposal");
    const prop = l.proposals.find((p) => p.by === "room" && p.target?.id === `${mapId}/1:11`);
    check(prop.state === "open" && prop.to === root && prop.target.kind === "contract" && JSON.stringify(prop.added) === JSON.stringify(["input: Employer name", "select: Marital status"]) && prop.removed.length === 0, `phase 4: the new inputs made an open contract proposal on the parent (added ${JSON.stringify(prop.added)})`);
    check(notices(l, under).length === 0 && notices(l, quote).length === 1, "phase 4: a contract change sends no heads-up");
    await select(L, root);
    await snap(L, `proposal-${prop.id}`, "contract-proposal-inputs.png");
    await L.click(`proposal-approve-${prop.id}`);
    await L.type("in-why", "Underwriting needs both fields");
    await L.click(`proposal-resolve-${prop.id}`);
    l = await L.until((x) => propOf(x, prop.id)?.state === "approved" && notices(x, under).some((n) => n.kind === "must-review"), 10000, "must review on underwriting");
    check(!notices(l, quote).some((n) => n.kind === "must-review") && !notices(l, root).some((n) => n.kind === "must-review"), "phase 4: approving it is must review for the branch whose scope holds the frame, and for no other");
    jobThreads = [...l.contextMaps.jobThreads];
    check(jobThreads.length === 3, `phase 4: three helper threads so far (${jobThreads.length})`);

    console.log("scenario 15: a refresh with no new version does nothing");
    const [jobs0, ops0, reads0] = [l.contextMaps.jobsStarted, l.contextMaps.itemOps, JSON.stringify(stats.frameReads)];
    await L.click(`map-refresh-${mapId}`);
    l = await L.until((x) => x.contextMaps.checked[mapId] && !x.contextMaps.busy[mapId], 60000, "checked");
    check(l.contextMaps.jobsStarted === jobs0 && l.contextMaps.itemOps === ops0 && JSON.stringify(stats.frameReads) === reads0, "phase 4: no new version: no helper thread, no item ops, no frame reads");

    console.log("scenario 15: a deleted frame keeps its region");
    fig.deleteFrame("1:13");
    await L.click(`map-refresh-${mapId}`);
    l = await L.until((x) => !itemOf(x, "1:13") && !x.contextMaps.busy[mapId], 60000, "frame removed");
    check(l.contextMaps.jobsStarted === jobs0, "phase 4: removing a frame needs no helper thread");
    m = await M.until((x) => regionOf(x, payRegion)?.frameRemoved && frameOf(x, `${mapId}/1:13`)?.removed, 10000, "Max sees the removed frame");
    check([l, m].every((s) => frameOf(s, `${mapId}/1:13`).hasImage && frameOf(s, `${mapId}/1:13`).title === "Payment"), 'phase 4: the region stays, listed under "Frame removed" with its stored image');
    await L.click("view-screens");
    await pickFrame(L, mapId, "1:13");
    check(await L.exists("screen-removed"), "phase 4: the canvas says the frame was removed");

    console.log("scenario 15: get_frame over HTTP");
    const srv = l.contextMaps.pullServer;
    const listed = (await rpc(srv, "tools/list", {}))?.result?.tools?.map((t) => t.name) ?? [];
    const gf = (await rpc(srv, "tools/call", { name: "get_frame", arguments: { regionId: quoteRegion } }))?.result;
    const pic = gf?.content?.find((c) => c.type === "image");
    const png = pic ? Buffer.from(pic.data, "base64") : Buffer.alloc(0);
    const out = gf?.structuredContent ?? {};
    check(listed.includes("get_frame"), "get_frame: listed by the app's MCP server");
    check(
      out.summary === itemOf(l, "1:10").summary && out.regions?.[0]?.label === "Quotation" && out.regions[0].x === regionOf(l, quoteRegion).x && out.regions[0].endpoints.includes("POST /quotes") && /Continue/.test(out.nodeData ?? ""),
      "get_frame: returns the description, node data, region bounds and endpoints",
    );
    check(pic?.mimeType === "image/png" && png.subarray(0, 8).equals(Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])) && png.readUInt32BE(16) === 39 && sha(png) === itemOf(l, "1:10").hash, "get_frame: the image is a PNG that decodes to the frame (same bytes as its hash)");

    console.log("scenario 15: a screen image added by hand");
    const handPng = path.join(tmp, "Checkout sketch.png");
    writeFileSync(handPng, makePng(120, 240, "checkout"));
    const added = await L.cmd(`add-screen ${handPng}`);
    check(added.ok, `add-screen: ${JSON.stringify(added)}`);
    const [handMap, handId] = added.id.split("/");
    l = await L.until((x) => frameOf(x, added.id)?.hasImage && x.screens.frame === added.id && x.screens.imageRect, 10000, "hand frame on canvas");
    const handQuote = await drawRegion(L, [0.08, 0.1, 0.92, 0.42]);
    await editRegion(L, { label: "Quote box", card: quote });
    await L.click("region-save");
    await L.until((x) => regionOf(x, handQuote)?.cardId === quote, 10000, "hand quote region");
    const handUnder = await drawRegion(L, [0.08, 0.55, 0.92, 0.9]);
    await editRegion(L, { label: "Underwriting panel", card: under });
    await L.click("region-save");
    l = await L.until((x) => regionOf(x, handUnder)?.cardId === under, 10000, "hand underwriting region");
    check(handMap === mapId && frameOf(l, added.id).title === "Checkout sketch", "phase 4: a PNG added by hand becomes a frame of the Figma map and carries regions");
    m = await M.until((x) => frameOf(x, added.id)?.hasImage, 20000, "Max has the hand image");
    check(true, "phase 4: Max sees the hand-added screen with its image");
    m = await M.until((x) => x.screens.frames.every((f) => f.hasImage), 20000, "Max has every current frame image");
    check(true, "phase 4: after the changes, Max has the new image of every changed frame");

    console.log("scenario 15: a status change recolours the region");
    const before = regionOf(m, handUnder).color;
    await select(L, under);
    await L.click("drop");
    await L.click("drop-confirm");
    m = await M.until((x) => regionOf(x, handUnder)?.status === "Dropped", 10000, "Max sees the dropped branch");
    check(regionOf(m, handUnder).color !== before && regionOf(m, underRegion).color === regionOf(m, handUnder).color && regionOf(m, handQuote).color === before, `phase 4: the region colour follows its branch status (${before} -> ${regionOf(m, handUnder).color}, word "${regionOf(m, handUnder).statusWord}")`);
    await M.click("panel-close").catch(() => {});
    await pickFrame(M, handMap, handId);
    await snap(M, "screen-canvas", "screen-view-two-regions.png");
    jobThreads = [...(await L.state()).contextMaps.jobThreads];
    archivedErr = await waitFor(async () => ((await provedArchived(jobThreads)) === null ? "ok" : null), 30000, "helper threads archived").catch(async () => provedArchived(jobThreads));
    check(archivedErr === "ok" && jobThreads.length === 3, `phase 4: all ${jobThreads.length} helper threads are archived (${archivedErr})`);

    // Lane 2: Lea, who added the Figma map, goes offline. Max still reads the frame and its node data from the room.
    console.log("scenario 15: the source owner goes offline");
    const nodeFiles = () => listFilesRecursive(path.join(dataM, "frames")).filter((f) => f.endsWith(".node.txt"));
    check(nodeFiles().length === 0 && !!itemOf(l, "1:10").nodeContentId, "offline owner: Max never read Figma himself, and the changed frame's node data is in the room");
    await L.stop();
    await M.click("view-context");
    m = await M.until((x) => !x.online.includes("Lea") && /Refresh needs Lea online/.test(figMap(x)?.ownerNote ?? ""), 15000, "Max sees the offline owner note");
    check(
      /^Last refreshed by Lea at .+\. Refresh needs Lea online\.$/.test(figMap(m).ownerNote) && (await M.exists(`map-owner-${mapId}`)) && !(await M.exists(`map-refresh-${mapId}`)) && Object.keys(m.contextMaps.errors).length === 0,
      `offline owner: Max sees "${figMap(m).ownerNote}" on the map, no refresh button and no error`,
    );
    await M.reveal(`map-${mapId}`);
    await M.snapTo(SHOTS ? path.join(SHOTS, "lane2") : null, "offline-owner.png", true);
    const mSrv = m.contextMaps.pullServer;
    const mgf = (await rpc(mSrv, "tools/call", { name: "get_frame", arguments: { regionId: quoteRegion } }))?.result;
    const mOut = mgf?.structuredContent ?? {};
    const mPic = mgf?.content?.find((c) => c.type === "image");
    check(
      /Continue/.test(mOut.nodeData ?? "") && /width="342"/.test(mOut.nodeData ?? "") && mPic?.mimeType === "image/png" && nodeFiles().length === 1,
      "get_frame for another member: with the owner offline, Max's thread gets the frame image and its node data (layers, bounds) from the room",
    );
  }

  // ---- Scenario 16 (CollabCore phase 4, second half): the question ledger. Max owns the board (the lead) and has no
  // T3 Code; Lea adds Figma, Notion and email threads, and her own agent reads them in helper threads. ----
  if (runs(16)) {
    figmaMcp16 = await startFakeMcpServer({ mode: "figma" });
    treeMcp16 = await startFakeMcpServer({ mode: "notion-tree", small: true });
    const fig = figmaMcp16.control.figma;
    const tree = treeMcp16.control.tree;
    const shots = SHOTS ? path.join(SHOTS, "phase4b") : null;
    const dataL = path.join(tmp, "p4b-lea");
    const dataM = path.join(tmp, "p4b-max");
    const emlDir = path.join(tmp, "p4b-eml");
    extraDirs.push(dataL, dataM);
    const L = new App("L", dataL, { COLLABCORE_ROOM_URL: roomUrl, COLLABCORE_MCP_FIGMA_URL: figmaMcp16.url, COLLABCORE_MCP_NOTION_URL: treeMcp16.url });
    const M = new App("M", dataM, { COLLABCORE_ROOM_URL: roomUrl, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
    apps.push(L, M);
    L.start();
    M.start();
    const sha = (b) => createHash("sha256").update(b).digest("hex");
    const pngDims = (b) => (b.length > 24 && b.readUInt32BE(12) === 0x49484452 ? [b.readUInt32BE(16), b.readUInt32BE(20)] : null);
    const rpc = async (server, method, params) => {
      const res = await fetch(server.url, { method: "POST", headers: { "Content-Type": "application/json", Authorization: `Bearer ${server.token}` }, body: JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }) });
      return res.status === 200 ? await res.json() : null;
    };
    const cardOf = (s, id) => s.cards.find((c) => c.id === id);
    const figMap = (s) => s.contextMaps.maps.find((m) => m.source === "Figma");
    const notionMap = (s) => s.contextMaps.maps.find((m) => m.source === "Notion");
    const regionOf = (s, id) => s.screens.regions.find((r) => r.id === id);
    const items = (s) => s.questions?.items ?? [];
    const item = (s, id) => items(s).find((i) => i.id === id);
    const byUrl = (s, url) => items(s).filter((i) => i.ask.url === url);
    const states = (s) => JSON.stringify(Object.fromEntries(items(s).map((i) => [i.id, [i.state, i.flags.filter((f) => f !== "no-owner").sort()]])));
    const select = async (app, id) => {
      await app.click(`rail-${id}`);
      await app.until((s) => s.selected === id, 5000, `${id} selected`);
    };
    const snap = async (app, id, file) => {
      if (id) await app.reveal(id);
      await app.snapTo(shots, file);
    };
    const lToken = () => JSON.parse(readFileSync(path.join(dataL, "auth.json"), "utf8")).tokens.access_token;
    const provedArchived = async (ids) => {
      for (const id of ids) {
        const r = await mcp(lToken(), "t3_thread_read", { threadId: id, limit: 1 });
        const t = r?.result?.structuredContent?.thread;
        if (!t || t.archived !== true) return `${id}: ${JSON.stringify(t ? { archived: t.archived, status: t.status } : r?.result ?? r)}`;
      }
      return null;
    };
    const threadText = async (threadId) => JSON.stringify((await mcp(lToken(), "t3_thread_read", { threadId, limit: 50 }))?.result?.structuredContent?.items ?? []);
    const drawRegion = async (app, [x0, y0, x1, y1]) => {
      const s = await app.until((x) => x.screens.imageRect, 10000, "image on the canvas");
      const [ix, iy, iw, ih] = s.screens.imageRect;
      const n = s.screens.regions.length;
      await app.cmd(`drag ${ix + x0 * iw} ${iy + y0 * ih} ${ix + x1 * iw} ${iy + y1 * ih}`);
      const t = await app.until((x) => x.screens.regions.length === n + 1 && x.screens.editor, 10000, "region drawn");
      return t.screens.editor.id;
    };
    const pickFrame = async (app, mapId, frameId) => {
      await app.click(`screen-frame-${mapId}-${frameId}`);
      return app.until((x) => x.screens.frame === `${mapId}/${frameId}` && x.screens.imageRect, 10000, `frame ${frameId} on the canvas`);
    };
    const checkSources = async (app, n) => {
      await app.click("view-questions");
      await app.click("q-check");
      let x = await app.until((y) => y.questions.checks === n && !y.questions.busy, 20 * 60000, `check ${n} of the sources`);
      // The items come back from the room after the check ends: wait until the list holds still for 2 s.
      for (let same = 0, prev = JSON.stringify(x.questions.items), t = Date.now(); same < 4 && Date.now() - t < 30000; ) {
        await new Promise((res) => setTimeout(res, 500));
        x = await app.state();
        const cur = JSON.stringify(x.questions.items);
        same = cur === prev && (n > 1 || x.questions.items.length > 0) ? same + 1 : 0;
        prev = cur;
      }
      return x;
    };

    console.log("scenario 16 setup: Max owns a stored board; Lea joins and connects T3 Code, Figma and Notion");
    await M.until((s) => s.screen === "name", 20000, "first run");
    await M.type("in-name", "Max");
    await M.click("continue");
    await M.until((s) => s.screen === "pick", 5000, "pick a board");
    await M.type("in-board", `Questions board ${TAG}`);
    await M.click("sharing-opt-stored");
    await M.until((s) => s.createSharingMode === "stored", 5000, "stored sharing picked");
    await M.click("create-board");
    let m = await M.until((x) => x.screen === "board" && x.live && x.sharingMode === "stored", 20000, "stored board open");
    const maxId = m.me.id;
    await M.click("share-link");
    const boardLink = (await M.state()).clipboard;
    await L.until((x) => x.screen === "name", 20000, "first run");
    await L.type("in-name", "Lea");
    await L.click("continue");
    await L.until((x) => x.screen === "pick", 5000, "pick a board");
    await L.type("in-link", boardLink);
    await L.click("join-board");
    let l = await L.until((x) => x.screen === "board" && x.live, 20000, "Lea joined");
    const leaId = l.me.id;
    l = await connectT3(L);
    check(l.questions.model === MODEL, `ledger setup: helper jobs will run on ${MODEL} (${l.questions.model})`);
    await L.until((x) => x.online.includes("Max") && x.boardOwner === "Max", 10000, "Max online and the board owner");
    for (const [menu, mcpSrv, source] of [["ctx-menu-figma", figmaMcp16, "figma"], ["ctx-menu-notion", treeMcp16, "notion"]]) {
      await L.click("view-context");
      await L.click("board-ctx-add");
      await L.until((x) => x.contextMenu, 5000, "context menu");
      await L.click(menu);
      await L.until((x) => x.sourceConnect?.stage === "signing-in" && x.webview?.current?.startsWith(`${mcpSrv.origin}/authorize`), 20000, `${source} sign-in page`);
      await L.webClick("Approve access", false, "source-connect-view");
      l = await L.until((x) => x.connectedSources?.includes(source) && !x.sourceConnect, 20000, `${source} connected`);
      if (l.contextPicker) await L.click("ctx-picker-cancel");
      if ((await L.state()).contextForm) await L.click("ctx-form-cancel");
    }

    console.log("scenario 16: a Figma map and a small Notion map");
    for (const [url, done] of [
      [fig.fileUrl, (x) => figMap(x)?.items.length === 4],
      [tree.rootUrl, (x) => notionMap(x)?.items.length > 0],
    ]) {
      await L.click("map-add");
      await L.until((x) => x.contextMaps.formOpen, 5000, "map form");
      await L.type("in-map-url", url);
      await L.click("map-build");
      l = await L.until((x) => (done(x) && Object.keys(x.contextMaps.busy).length === 0) || Object.keys(x.contextMaps.errors).length > 0, 6 * 60000, `map of ${url}`).catch(async (e) => {
        const x = await L.state();
        throw new Error(`${e.message}: ${JSON.stringify({ maps: x.contextMaps.maps.map((m) => [m.source, m.items.length]), busy: x.contextMaps.busy, errors: x.contextMaps.errors, form: x.contextMaps.formOpen })}`);
      });
      check(Object.keys(l.contextMaps.errors).length === 0, `ledger setup: map built (${JSON.stringify(l.contextMaps.errors)})`);
    }
    const figMapId = figMap(l).id;
    const notionMapId = notionMap(l).id;
    const mapJobs = l.contextMaps.jobsStarted;
    const [dupA, dupB] = tree.duplicateIds;
    check(notionMap(l).items.some((i) => (i.id === dupA && i.duplicateOf === dupB) || (i.id === dupB && i.duplicateOf === dupA)), "ledger setup: the two near-duplicate final specs are marked at ingest");

    console.log("scenario 16: branches and regions");
    const root = await newCard(L, "Quote app", "Ship the quote app");
    const quote = await newCard(L, "Quotation", "Build the quotation box", { parent: root });
    const under = await newCard(L, "Underwriting", "Build the underwriting panel", { parent: root, assignee: maxId });
    const pay = await newCard(L, "Payments", "Build card entry", { parent: root, assignee: maxId });
    await L.click("view-screens");
    const regionFor = async (frame, rect, label, card) => {
      await pickFrame(L, figMapId, frame);
      const id = await drawRegion(L, rect);
      await L.type("in-region-label", label);
      await L.click("region-card-pick");
      await L.click(`region-card-${card}`);
      await L.click("region-save");
      await L.until((x) => regionOf(x, id)?.cardId === card, 10000, `${label} region saved`);
      return id;
    };
    const quoteRegion = await regionFor("1:10", [0.05, 0.05, 0.95, 0.6], "Quotation", quote);
    const underRegion = await regionFor("1:11", [0.05, 0.05, 0.95, 0.9], "Underwriting", under);
    const payRegion = await regionFor("1:13", [0.0, 0.0, 1.0, 0.6], "Card entry", pay);

    console.log("scenario 16: Lea starts her branch; a decision is made and pulled into it");
    await select(L, quote);
    await L.click("pick-project");
    await L.click(`project-opt-${(await L.state()).projects.indexOf("No project")}`);
    await L.click("pick-model");
    await L.click(`model-opt-${(await L.state()).modelKeys.indexOf(MODEL)}`);
    await L.click("launch");
    l = await L.until((x) => cardOf(x, quote)?.threadId, 30000, "Quotation launched");
    const quoteThread = cardOf(l, quote).threadId;
    extraThreadsToArchive.push({ dataDir: dataL, threadId: quoteThread });
    const srv = l.contextMaps.pullServer;
    const sent = (await rpc(srv, "tools/call", { name: "send_proposal", arguments: { cardId: quote, change: "Brokers cannot request a second re-quote.", reason: "Agreed with underwriting.", targetKind: "region", targetId: quoteRegion } }))?.result?.structuredContent;
    check(sent?.state === "open", `ledger setup: Lea proposes a rule from her branch (${JSON.stringify(sent)})`);
    await select(L, root);
    await L.click(`proposal-approve-${sent.id}`);
    await L.type("in-why", "Keeps quotes stable");
    await L.click(`proposal-resolve-${sent.id}`);
    l = await L.until((x) => (x.decisions ?? []).some((d) => d.proposalId === sent.id) && cardOf(x, quote)?.notices.some((n) => n.kind === "heads-up"), 15000, "decision and heads-up");
    const ruleDecision = l.decisions.find((d) => d.proposalId === sent.id).id;
    const headsUp = cardOf(l, quote).notices.find((n) => n.kind === "heads-up").id;
    await select(L, quote);
    await L.click(`notice-pull-${headsUp}`);
    l = await L.until((x) => cardOf(x, quote).notices.find((n) => n.id === headsUp)?.state === "pulled", 30000, "heads-up pulled");
    check(true, "ledger setup: the decision's heads-up was pulled into the Quotation thread");

    console.log("scenario 16: the sources: Figma comments, Notion comments, four email threads");
    const fc6 = fig.addComment({ nodeId: "1:11", author: "Dana Reyes", message: "Can we drop the promo code box from this screen?", at: "2026-12-06T10:00:00Z" });
    const fc7 = fig.addComment({ parentId: fc6, author: "Priya Shah", message: "ok", at: "2026-12-06T11:00:00Z" });
    const quotesApi = tree.idByTitle("Quotes API");
    const leeText = "No, POST /quotes must not take a currency field. All prices stay in GBP.";
    const cmtLee = tree.addComment(quotesApi, { author: "Lee Park", text: leeText });
    const { files: eml, EML } = makeEmlFixtures(emlDir);
    const ledgerFiles = makeLedgerEmails(path.join(emlDir, "first"), { updateAt: "2026-12-13T09:00:00Z" });
    for (const f of [eml.answer, eml.ambiguous, eml.png, ledgerFiles.currency]) {
      const r = await L.cmd(`add-email ${f}`);
      check(r.ok, `email file added: ${path.basename(f)} (${JSON.stringify(r)})`);
    }

    console.log("scenario 16: check sources: plain code gathers, Lea's agent reads and links");
    const t0 = Date.now();
    l = await checkSources(L, 1);
    console.log(`  checked in ${Math.round((Date.now() - t0) / 1000)} s; error: ${l.questions.error}`);
    check(!l.questions.error, `ledger: the check ran without an error (${l.questions.error})`);
    const figUrl = (node, id) => `${fig.fileUrl}?node-id=${node.replace(":", "-")}#${id}`;
    const notionUrl = (id) => `${tree.urlOf(quotesApi)}?d=${id}`;
    const want = [
      ...["fc1", "fc2", "fc3", "fc4", "fc5", fc6, fc7].map((id) => `figma:${id}`),
      ...["cmt001", "cmt002", cmtLee].map((id) => `notion:${id}`),
      ...["answer-1@example.com", "answer-1@example.com#q1", "amb-4@example.com", "amb-4@example.com#q1", "amb-4@example.com#q2", "amb-4@example.com#q3", "png-2@example.com", "png-2@example.com#q1", "currency-1@example.com"].map((id) => `email:${id}`),
    ].sort();
    check(JSON.stringify([...l.questions.lastCollect].sort()) === JSON.stringify(want), `ledger (plain code): every comment, reply and email message was gathered, quoted messages split out of the threads (${l.questions.lastCollect.length}: ${JSON.stringify([...l.questions.lastCollect].sort())})`);
    const qThreads1 = [...l.questions.jobThreads];
    check(qThreads1.length === 2 && l.questions.jobsStarted === 2, `ledger: one helper thread read the asks and the screenshot, one linked the answers (${qThreads1.length})`);
    check(l.questions.model === MODEL && items(l).filter((i) => !i.id.startsWith("qd")).every((i) => i.ingested.model === MODEL.split("/")[1] && i.ingested.by === "Lea"), "ledger: every record names who ingested it (Lea) and the small model");

    // Answered by a later email (model judgement: the link; plain code: quotes, authors, times, links).
    const ask1 = byUrl(l, figUrl("1:10", "fc1"))[0];
    check(ask1 && ask1.ask.quote === "Should the vehicle year be mandatory?" && ask1.ask.author === "Dana Reyes" && ask1.ask.at === "2026-12-02T10:00:00Z" && ask1.ask.crop && ask1.ask.cropSize, `ledger: the Figma comment keeps its exact quote, author, time, deep link and crop (${JSON.stringify(ask1?.ask ?? items(l).map((i) => [i.ask.url.split("/").pop(), i.ask.quote.slice(0, 50), i.state]))})`);
    check(
      ask1.state === "answered" && ask1.answer.quote.includes(EML.answer.answerQuote) && ask1.answer.author === "Priya Shah" && ask1.answer.at === "2026-12-09T10:15:00Z" && ask1.answer.ref === "answer-1@example.com in answers-figma-comment.eml" && ask1.answer.url === "" && ask1.answer.why.length > 0,
      `ledger [model link]: the unclosed Figma comment shows as answered by the later email, with both quotes, both links and why (${ask1.state}: ${JSON.stringify(ask1.answer)})`,
    );
    // Answer inside a screenshot (row 1).
    const textPng = makeTextPng(["DECISION LOG", "DECISION 11 DEC: THE LICENCE", "NUMBER MOVES TO THE PAYMENT", "STEP."]);
    const ask3 = items(l).find((i) => i.state === "answered" && i.answer?.ref?.startsWith("png-2@example.com in ") && i.answer.attachment);
    check(
      ask3 && ask3.answer.quote.startsWith(EML.png.bodyText) && /licence number moves to the payment step/i.test((ask3.answer.attachment?.text ?? "").replace(/\s+/g, " ")) && JSON.stringify(ask3.answer.cropSize) === JSON.stringify(pngDims(textPng)),
      `row 1 [model vision + link]: a question answered only inside a screenshot shows as answered, with the screenshot and its text as proof (${JSON.stringify(ask3 && { q: ask3.ask.quote, a: ask3.answer })})`,
    );
    // Open on its region with crop.
    const ask4s = byUrl(l, figUrl("1:13", "fc4"));
    const ask4 = ask4s.find((i) => i.ask.quote.startsWith("Do we store the card number?"));
    const frame13 = pngDims(fig.imagePng("1:13"));
    const pin4 = [50 / 390, 200 / 844];
    const box = [Math.min(Math.max(pin4[0] - 0.25, 0), 0.5), Math.min(Math.max(pin4[1] - 0.125, 0), 0.75)];
    const cropWant = [Math.min(Math.round(0.5 * frame13[0]), frame13[0] - Math.round(box[0] * frame13[0])), Math.min(Math.round(0.25 * frame13[1]), frame13[1] - Math.round(box[1] * frame13[1]))];
    check(
      ask4 && ask4.state === "open" && ask4.ask.quote.startsWith("Do we store the card number?") && ask4.ask.author === "Sam Ortiz" && ask4.ask.at === "2026-12-04T12:00:00Z" && ask4.regionId === payRegion && ask4.owner === "Max" && JSON.stringify(ask4.ask.cropSize) === JSON.stringify(cropWant),
      `ledger: an unanswered comment is open on its region, owned by the branch's driver, with its quote, author, time, link and a crop of the pin area (${JSON.stringify(ask4?.ask)}; crop wanted ${cropWant})`,
    );
    const ask5 = byUrl(l, figUrl("1:12", "fc5"))[0];
    check(ask5?.state === "open" && ask5.closedInSource, `ledger [model: nothing answers it]: a comment resolved in Figma but never answered stays open and shows "Closed in Figma" (${ask5?.state})`);
    // Conflict (row 4).
    const conflict = byUrl(l, notionUrl("cmt001"))[0];
    const sides = conflict ? [conflict.answer?.quote, ...conflict.others.map((o) => o.quote)].sort() : [];
    check(
      conflict?.flags.includes("conflict") && conflict.state === "possibly" && JSON.stringify(sides) === JSON.stringify([LEDGER_EML.currency.quote, leeText].sort()) && [conflict.answer, ...conflict.others].some((p) => p.url === notionUrl(cmtLee)) && [conflict.answer, ...conflict.others].some((p) => p.ref === "currency-1@example.com in currency-answer.eml"),
      `row 4 [model: conflict]: sources that disagree are both shown with quote and link, and the newest does not win (${JSON.stringify(conflict && { flags: conflict.flags, state: conflict.state, sides })})`,
    );
    m = await M.until((x) => x.asks.some((a) => a.to === "Max" && a.from === "Lea" && a.note.includes(`[question ${conflict.id}]`)), 15000, "conflict raised to the lead");
    check(m.asks.find((a) => a.note.includes(`[question ${conflict.id}]`)).note.includes("disagree"), "row 4: the conflict is raised to the lead (the board owner) as an ask on the root card");
    // Ambiguous yes (row 6).
    const emailQs = Object.fromEntries(EML.ambiguous.questions.map((q) => [q.author, items(l).find((i) => i.ask.source === "Email" && i.ask.author === q.author && i.ask.quote === q.quote)]));
    check(Object.values(emailQs).every(Boolean), `ledger (plain code + model asks): the three questions quoted inside one email thread are three items with exact quotes and authors`);
    const ambIds = Object.values(emailQs).map((i) => i.id);
    const amb = items(l).find((i) => i.flags.includes("ambiguous") && i.candidates.length >= 2 && i.candidates.every((c) => ambIds.includes(c)));
    check(amb && amb.state === "possibly" && amb.answer.quote === "yes", `row 6 [model: ambiguous]: a bare "yes" is linked only as possibly answered and lists the questions it could mean (${JSON.stringify(amb && { candidates: amb.candidates, state: amb.state })})`);
    // Duplicate final spec (row 8, plain code).
    const dup = items(l).find((i) => i.id.startsWith("qd") && JSON.stringify([...i.candidates].sort()) === JSON.stringify([`${notionMapId}/${dupA}`, `${notionMapId}/${dupB}`].sort()));
    check(
      dup && dup.state === "open" && JSON.stringify([...dup.candidates].sort()) === JSON.stringify([`${notionMapId}/${dupA}`, `${notionMapId}/${dupB}`].sort()) && dup.ask.url === tree.urlOf(dupB) && dup.flags.includes("duplicate"),
      `row 8 (plain code): two near-duplicate final specs are one open item naming both pages, linked to the one edited last (${JSON.stringify(dup && { c: dup.candidates, url: dup.ask.url })})`,
    );
    // No owner (row 7, plain code).
    const sam = emailQs["Sam Ortiz"];
    check(items(l).filter((i) => i.ask.source === "Email" && i.state === "open").every((i) => i.owner === null && i.flags.includes("no-owner")) && ask4.flags.every((f) => f !== "no-owner"), "row 7 (plain code): open email questions have no branch, so no owner; they are flagged for the lead");
    // Counts.
    const openIds = items(l).filter((i) => i.state === "open" || i.state === "possibly").map((i) => i.id);
    check(l.questions.openCount === openIds.length, `ledger: the open count is open plus possibly answered (${l.questions.openCount})`);
    await L.click("view-map");
    check(await L.exists(`card-questions-${root}`), "ledger: the root card shows the count of open questions");
    await L.click("view-questions");
    await snap(L, null, "questions-mixed-states.png");
    // Max sees every state.
    m = await M.until((x) => states(x) === states(l), 20000, "Max sees the same items");
    check(items(m).length === items(l).length, `ledger: Max sees all ${items(m).length} items in the same states`);
    check(byUrl(m, figUrl("1:13", "fc4"))[0]?.ask.cropSize?.length === 2, "ledger: Max downloaded and decrypted the crop from the content store");

    console.log("scenario 16: confirm, reject, pick, own, decide");
    const ask6 = byUrl(l, figUrl("1:11", fc6))[0];
    check(ask6?.state === "possibly" && ask6.answer.quote === "ok" && (await L.exists(`q-confirm-${ask6.id}`)) && (await L.exists(`q-reject-${ask6.id}`)), `possibly answered [model: a bare "ok" is never sure]: shows Confirm and Reject (${ask6?.state})`);
    await snap(L, `q-${ask6.id}`, "possibly-answered.png");
    await L.click(`q-confirm-${ask6.id}`);
    l = await L.until((x) => item(x, ask6.id)?.state === "confirmed" && (x.decisions ?? []).some((d) => d.ledgerId === ask6.id), 15000, "confirmed");
    const conf = l.decisions.find((d) => d.ledgerId === ask6.id);
    check(conf.outcome === "confirmed" && conf.byName === "Lea", "possibly answered: Confirm makes it confirmed and the Decisions log names who confirmed");
    m = await M.until((x) => item(x, ask6.id)?.state === "confirmed" && x.decisions.some((d) => d.ledgerId === ask6.id), 10000, "Max sees the confirmation");
    await M.click("view-questions");
    await snap(M, `q-${conflict.id}`, "conflict-side-by-side.png");
    await M.click(`q-reject-${conflict.id}`);
    m = await M.until((x) => item(x, conflict.id)?.state === "open" && !item(x, conflict.id).answer, 10000, "rejected");
    l = await L.until((x) => item(x, conflict.id)?.state === "open", 10000, "Lea sees the rejection");
    check(true, "possibly answered: Reject (by the lead) returns it to open, for both members");
    // Row 2: a decision never written down.
    await M.click(`q-decide-${ask5.id}`);
    await M.type("in-q-decision", "The summary layout is final. Agreed on the Tuesday call.");
    await M.click("q-decide-save");
    m = await M.until((x) => item(x, ask5.id)?.state === "superseded" && x.decisions.some((d) => d.ledgerId === ask5.id), 10000, "settled by a decision");
    const d2 = m.decisions.find((d) => d.ledgerId === ask5.id);
    l = await L.until((x) => item(x, ask5.id)?.state === "superseded", 10000, "Lea sees it settled");
    check(d2.outcome === "logged" && d2.byName === "Max" && item(l, ask5.id).decisionId === d2.id && item(l, ask5.id).answer.author === "Max" && item(l, ask5.id).answer.at === d2.at, "row 2: an item with no written answer stays open until someone logs the decision by hand; it then shows settled by that decision, with who and when");
    // Row 7: the lead gives an owner.
    await M.click(`q-owner-${sam.id}`);
    await M.click(`q-owner-${sam.id}-${leaId}`);
    l = await L.until((x) => item(x, sam.id)?.owner === "Lea" && !item(x, sam.id).flags.includes("no-owner"), 10000, "owner set");
    check(true, "row 7: the board owner assigns an owner; the item shows who raised it and who owns it");
    // Row 6: a person picks what the "yes" meant.
    const pickIdx = amb.candidates.findIndex((c) => c !== sam.id);
    const picked = amb.candidates[pickIdx];
    await L.click(`q-pick-${amb.id}-${pickIdx}`);
    l = await L.until((x) => item(x, picked)?.state === "confirmed" && item(x, sam.id)?.state === "open" && !item(x, sam.id).flags.includes("ambiguous"), 15000, "picked");
    check(l.decisions.some((d) => d.ledgerId === picked && d.outcome === "confirmed" && d.byName === "Lea"), "row 6: a person picks the question the reply answers; it is confirmed and the others return to open");
    // Row 8: the lead picks the main copy.
    await snap(M, `q-${dup.id}`, "duplicate-spec.png");
    check(await M.exists(`q-last-${dup.id}`), "row 8: the view says which page was edited last");
    m = await M.until((x) => x.asks.some((a) => a.to === "Max" && a.note.includes(`[question ${dup.id}]`)), 15000, "duplicate raised to the lead");
    check(/edited last/.test(m.asks.find((a) => a.note.includes(`[question ${dup.id}]`)).note), "row 8: the lead is asked to pick the main copy, told which page was edited last");
    const aIdx = dup.candidates.indexOf(`${notionMapId}/${dupA}`);
    await M.click(`q-canon-${dup.id}-${aIdx}`);
    m = await M.until((x) => item(x, dup.id)?.state === "superseded" && x.decisions.some((d) => d.ledgerId === dup.id && d.target?.kind === "page" && d.target.id === `${notionMapId}/${dupA}`), 10000, "main copy picked");
    check(await M.exists(`q-main-${dup.id}`), "row 8: the lead picks the main copy; it is logged as a decision on that page and shown on the item");

    console.log("scenario 16: a branch marked done while its screen still has open questions");
    const jobs1 = l.questions.jobsStarted;
    await select(M, pay);
    await M.click("mark-done");
    await M.until((x) => x.finishing === pay, 5000, "done asks for a summary");
    await M.click("done-confirm");
    await L.until((x) => cardOf(x, pay)?.status === "Done", 10000, "Lea sees Payments done");
    l = await checkSources(L, 2);
    check(l.questions.jobsStarted === jobs1 && l.questions.lastCollect.length === 0, "refresh: a check with nothing new starts no helper thread");
    check(byUrl(l, figUrl("1:13", "fc4")).every((i) => i.flags.includes("mismatch") && i.doneBranch === "Payments"), "row 5 (plain code): an open item on the region of a branch marked done is flagged as a mismatch (the branch card stands for the ticket)");
    await L.click("view-screens");
    await pickFrame(L, figMapId, "1:13");
    check((await L.exists(`pin-${ask4.id}`)) && (await L.exists(`region-mismatch-${payRegion}`)), "ledger: the open question is a pin on its region, and the region shows the mismatch");
    await snap(L, null, "screens-pins.png");
    m = await M.until((x) => x.questions.byCard[pay]?.length > 0, 10000, "Max: Payments has open items");
    check(JSON.stringify(m.questions.byCard[pay].sort()) === JSON.stringify(ask4s.map((i) => i.id).sort()) && !m.questions.byCard[quote].some((id) => ask4s.some((i) => i.id === id)), "ledger: a branch sees only the open items in its own scope");
    await select(M, pay);
    check((await M.exists(`panel-q-${ask4.id}`)) && (await M.exists(`panel-mismatch-${pay}`)), "row 5: the branch panel lists its open question and the mismatch with the screen's link");
    await L.click(`pin-${ask4.id}`);
    l = await L.until((x) => x.view === "questions" && x.questions.focus === ask4.id, 5000, "pin opens the question");
    await snap(L, `q-${ask4.id}`, "open-item-with-proof.png");
    check(true, "ledger: a pin opens its question with its proof");
    await snap(L, `q-${ask3.id}`, "answered-with-screenshot.png");
    await snap(L, `q-${ask1.id}`, "answered-both-proofs.png");

    console.log("scenario 16: the threads' MCP tools");
    const lo = (await rpc(srv, "tools/call", { name: "list_open_items", arguments: { cardId: pay } }))?.result?.structuredContent;
    check(JSON.stringify(lo?.items.map((i) => i.id).sort()) === JSON.stringify(l.questions.byCard[pay].sort()) && lo.items[0].ask.quote === item(l, lo.items[0].id).ask.quote, "MCP: list_open_items returns the open items in the card's scope, as the view shows them");
    const gi = (await rpc(srv, "tools/call", { name: "get_item", arguments: { id: ask4.id } }))?.result;
    const gImg = gi?.content?.find((c) => c.type === "image");
    const gPng = gImg ? Buffer.from(gImg.data, "base64") : Buffer.alloc(0);
    const g = gi?.structuredContent;
    check(g && ["quote", "author", "at", "url"].every((k) => g.ask[k] === item(l, ask4.id).ask[k]) && g.state === item(l, ask4.id).state && JSON.stringify(pngDims(gPng)) === JSON.stringify(cropWant), `MCP: get_item returns the item with its full proof and a decodable crop of the pin area (${JSON.stringify(pngDims(gPng))})`);

    console.log("scenario 16: asking with proof, and sending to a thread");
    await L.click(`q-ask-${ask4.id}`);
    await L.type("in-q-note", "Can legal confirm?");
    await L.click("q-ask-send");
    m = await M.until((x) => x.asks.some((a) => a.note.includes(`[question ${ask4.id}]`)), 10000, "Max got the ask");
    const asked = m.asks.find((a) => a.note.includes(`[question ${ask4.id}]`));
    check(asked.to === "Max" && asked.note.startsWith("Can legal confirm?") && asked.note.includes("Do we store the card number?") && asked.note.includes(figUrl("1:13", "fc4")), `Ask about this: the lead gets the question with its quote and link; the crop shows under it (${JSON.stringify(asked.note)})`);
    await L.click(`q-thread-${ask1.id}`);
    const inThread = await waitFor(async () => ((await threadText(quoteThread)).includes("Should the vehicle year be mandatory?") ? true : null), 30000, "item in the thread");
    check(inThread === true, "Send to thread: the driver sends the item with its proof into the branch's own T3 thread");

    console.log("scenario 16: a deleted frame");
    fig.deleteFrame("1:13");
    await L.click("view-context");
    await L.click(`map-refresh-${figMapId}`);
    l = await L.until((x) => !figMap(x).items.some((i) => i.id === "1:13") && !x.contextMaps.busy[figMapId], 60000, "frame removed");
    l = await checkSources(L, 3);
    check(l.questions.jobsStarted === jobs1 && l.contextMaps.jobsStarted === mapJobs, "row 3: removing a frame and checking again need no helper thread");
    const orphan = item(l, ask4.id);
    check(orphan.flags.includes("orphaned") && orphan.state === "open" && JSON.stringify(orphan.ask.cropSize) === JSON.stringify(cropWant) && (await L.exists(`q-close-${ask4.id}`)) && (await L.exists(`q-move-${ask4.id}`)), "row 3 (plain code): a comment on a deleted frame is flagged, keeps its stored crop, and offers Close and Move");
    await M.until((x) => item(x, ask4.id)?.flags.includes("orphaned"), 10000, "Max sees the orphan");
    await snap(L, `q-${ask4.id}`, "orphaned-item.png");

    console.log("scenario 16: refresh with a new reply and a new email");
    const before = items(l);
    const openBefore = before.filter((i) => (i.state === "open" || i.state === "possibly") && !i.id.startsWith("qd") && !i.id.startsWith("qm")).map((i) => i.id).sort();
    const fc8 = fig.addComment({ parentId: "fc4", author: "Lee Park", message: "Legal says we never store the card number.", at: new Date().toISOString() });
    const later = makeLedgerEmails(path.join(emlDir, "later"), { updateAt: new Date(Date.now() + 1000).toISOString() });
    check((await L.cmd(`add-email ${later.update}`)).ok, "refresh: a new email thread file added");
    l = await checkSources(L, 4);
    check(!l.questions.error, `refresh: no error (${l.questions.error})`);
    check(JSON.stringify([...l.questions.lastCollect].sort()) === JSON.stringify([`email:requote-1@example.com`, `figma:${fc8}`].sort()) && l.questions.jobsStarted === jobs1 + 2, `refresh: only the new reply and the new email go to the agent (${JSON.stringify(l.questions.lastCollect)}), in two helper threads`);
    const asks2 = l.questions.lastLink.asks;
    const known = new Set(before.map((i) => i.id));
    check(openBefore.every((id) => asks2.includes(id)) && asks2.every((id) => openBefore.includes(id) || !known.has(id)), `refresh (job input): only open and possibly answered items are checked again (${asks2.length} asks; ${openBefore.length} were open)`);
    // Row 9: the update contradicts the logged decision.
    const samNow = item(l, sam.id);
    check(samNow.flags.includes("reversed") && samNow.decisionId === ruleDecision, `row 9 [model: contradiction]: the new email answers the open question and contradicts the logged decision (${JSON.stringify({ flags: samNow.flags, decisionId: samNow.decisionId, state: samNow.state })})`);
    m = await M.until((x) => x.decisions.find((d) => d.id === ruleDecision)?.possiblyReversedBy === sam.id && (x.allNotices ?? []).some((n) => n.kind === "reversed" && n.to === quote), 15000, "decision marked and branch told");
    await M.click("view-decisions");
    check(await M.exists(`decision-reversed-${ruleDecision}`), "row 9: the decision shows as possibly reversed in the Decisions log, and the branch that pulled it gets a reversed notice");

    console.log("scenario 16: every helper thread is archived");
    const all = [...l.questions.jobThreads, ...l.contextMaps.jobThreads];
    const archivedErr = await waitFor(async () => ((await provedArchived(all)) === null ? "ok" : null), 30000, "helper threads archived").catch(async () => provedArchived(all));
    check(archivedErr === "ok", `ledger: all ${all.length} helper threads are archived (${l.contextMaps.jobThreads.length} for the maps, ${l.questions.jobThreads.length} for the questions) (${archivedErr})`);
  }

  // ---- Scenario 19 (phase 2, lane 3): page attachments, a Google Drive map, Notion's real fetch format with a child database,
  // the item cap on the card, a real agent through the pull server, pull-register against a stand-in T3 Code, and the shipped
  // ingest skill. Vic (V) owns a stored board; Xan (X) joins with a stand-in T3 Code; Wyn (W) builds a map past a lowered cap. ----
  if (runs(19)) {
    treeMcp19 = await startFakeMcpServer({ mode: "notion-tree", small: true });
    driveMcp19 = await startFakeMcpServer({ mode: "gdrive" });
    fakeT319 = await startFakeT3Server();
    const tree = treeMcp19.control.tree;
    const drive = driveMcp19.control.drive;
    const quotesId = tree.idByTitle("Quotes");
    const quotesApi = tree.idByTitle("Quotes API");
    tree.addAttachment(quotesApi, { kind: "image", name: "rate-card.png", caption: "Rate card screenshot", bytes: makeTextPng(["RATE CARD", "CODE ZETA 4821"], 6) });
    tree.addAttachment(quotesApi, { kind: "pdf", name: "refund-terms.pdf", caption: "Refund terms", bytes: makePdf(["Refund terms for quotes.", "Refunds above 750 EUR need a second approver.", "Reference KAPPA 3390."]) });
    const ratesDb = tree.addDatabase(quotesId, "Rate tables", "Columns: Region (title), Base rate (number), Updated (date). UNIQUE_RATES_DB_V1");
    const shots = SHOTS ? path.join(SHOTS, "phase2-lane3") : null;
    const dataV = path.join(tmp, "l3-vic");
    const dataX = path.join(tmp, "l3-xan");
    const dataW = path.join(tmp, "l3-wyn");
    extraDirs.push(dataV, dataX, dataW);
    // Xan's app talks to the stand-in T3 Code with a made-up token; it never reaches the live one.
    mkdirSync(dataX, { recursive: true });
    writeFileSync(path.join(dataX, "auth.json"), JSON.stringify({ tokens: { access_token: "fake-t3-token", scope: "orchestration:read orchestration:operate" } }));
    // The test build fails the read of the page ids in this file, like a helper thread that fails.
    const failFile = path.join(tmp, "l3-fail-read.txt");
    writeFileSync(failFile, "");
    const V = new App("V", dataV, { COLLABCORE_ROOM_URL: roomUrl, COLLABCORE_MCP_NOTION_URL: treeMcp19.url, COLLABCORE_MCP_GOOGLE_DRIVE_URL: driveMcp19.url, COLLABCORE_TEST_FAIL_READ: failFile });
    const X = new App("X", dataX, { COLLABCORE_ROOM_URL: roomUrl, T3_ORIGIN: fakeT319.origin });
    const W = new App("W", dataW, { COLLABCORE_ROOM_URL: roomUrl, COLLABCORE_MCP_NOTION_URL: treeMcp19.url, COLLABCORE_TEST_MAX_ITEMS: "3" });
    apps.push(V, X, W);
    V.start();
    X.start();
    W.start();
    const rpc = async (server, method, params, token = server.token) => {
      const res = await fetch(server.url, { method: "POST", headers: { "Content-Type": "application/json", Authorization: `Bearer ${token}` }, body: JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }) });
      return { status: res.status, body: res.status === 200 ? await res.json() : null };
    };
    const tool = async (server, name, args) => (await rpc(server, "tools/call", { name, arguments: args })).body?.result?.structuredContent;
    const mapBy = (s, source) => s.contextMaps.maps.find((m) => m.source === source);
    const noErrors = (s) => Object.keys(s.contextMaps.errors).length === 0;
    const firstRun = async (app, name) => {
      await app.until((s) => s.screen === "name", 20000, "first run");
      await app.type("in-name", name);
      await app.click("continue");
      await app.until((s) => s.screen === "pick", 5000, "pick a board");
    };
    const storedBoard = async (app, title) => {
      await app.type("in-board", title);
      await app.click("sharing-opt-stored");
      await app.until((s) => s.createSharingMode === "stored", 5000, "stored sharing picked");
      await app.click("create-board");
      return app.until((s) => s.screen === "board" && s.live && s.sharingMode === "stored", 20000, "stored board open");
    };
    const connectSource = async (app, menuId, server, key) => {
      await app.click("view-context");
      await app.click("board-ctx-add");
      await app.until((s) => s.contextMenu, 5000, "context menu");
      await app.click(menuId);
      await app.until((s) => s.sourceConnect?.stage === "signing-in" && s.webview?.current?.startsWith(`${server.origin}/authorize`), 20000, `${key} sign-in page`);
      await app.webClick("Approve access", false, "source-connect-view");
      await app.until((s) => s.connectedSources?.includes(key) && s.contextPicker && !s.contextPicker.loading, 20000, `${key} connected`);
      await app.click("ctx-picker-cancel");
    };
    const buildMap = async (app, url, done, what) => {
      await app.click("view-context");
      await app.click("map-add");
      await app.until((s) => s.contextMaps.formOpen, 5000, "map form");
      await app.type("in-map-url", url);
      await app.click("map-build");
      return app.until((s) => (done(s) && Object.keys(s.contextMaps.busy).length === 0) || !noErrors(s), 15 * 60000, what);
    };
    const tokenOf = (dir) => JSON.parse(readFileSync(path.join(dir, "auth.json"), "utf8")).tokens.access_token;
    const archivedIn = async (dir, ids) => {
      for (const id of ids) {
        const t = (await mcp(tokenOf(dir), "t3_thread_read", { threadId: id, limit: 1 }))?.result?.structuredContent?.thread;
        if (!t || t.archived !== true) return `${id}: ${JSON.stringify(t ? { archived: t.archived, status: t.status } : null)}`;
      }
      return null;
    };

    console.log("scenario 19 setup: Vic's stored board, T3 Code, Notion and Google Drive through the app's own connections");
    await firstRun(V, "Vic");
    await storedBoard(V, `Lane3 board ${TAG}`);
    let v = await connectT3(V);
    const vicId = v.me.id;
    await V.click("board-project-change");
    await V.click(`board-project-opt-${v.projects.indexOf("No project")}`);
    await V.until((s) => s.boardProject === "No project", 10000, "board project set");
    await connectSource(V, "ctx-menu-notion", treeMcp19, "notion");
    await connectSource(V, "ctx-menu-drive", driveMcp19, "google-drive");
    check(true, "lane 3: Vic connected Notion and Google Drive through the app's own MCP connections");

    console.log("scenario 19: a Notion map from the real fetch format, with a child database and two page attachments");
    treeMcp19.control.resetCounts();
    const pagesWant = tree.list();
    v = await buildMap(V, tree.rootUrl, (s) => mapBy(s, "Notion")?.items.filter((i) => i.kind === "attachment").length === 2, "Notion map with attachments");
    check(noErrors(v), `lane 3: the Notion map built with no error ${JSON.stringify(v.contextMaps.errors)}`);
    const nmap = mapBy(v, "Notion");
    const pageItems = nmap.items.filter((i) => i.kind === "page");
    check(
      pageItems.length === pagesWant.length && pagesWant.every((w) => pageItems.find((i) => i.id === w.id)?.parentId === w.parentId && pageItems.find((i) => i.id === w.id).title === w.title),
      `notion format: the crawl followed <page url> sub-pages and a <database url> child inside notion-fetch's <content> (${pageItems.length} of ${pagesWant.length} pages, same parents)`,
    );
    check(pageItems.find((i) => i.id === ratesDb)?.parentId === quotesId, "notion format: the child database is a node under its page");
    check((treeMcp19.control.stats.perTool["notion-fetch"] ?? 0) === pagesWant.length, `notion format: one notion-fetch per node (${treeMcp19.control.stats.perTool["notion-fetch"]})`);
    check(pageItems.every((i) => i.editedAt === pagesWant.find((w) => w.id === i.id).editedAt), "notion format: the edit time comes from the fetch result's metadata");
    const srv = v.contextMaps.pullServer;
    let same = 0;
    for (const w of pagesWant) if ((await tool(srv, "get_page", { id: `${nmap.id}/${w.id}` }))?.text === tree.render(w.id)) same += 1;
    check(same === pagesWant.length, `notion format: the stored copy is the page without the "Here is the result" line (${same} of ${pagesWant.length})`);

    const atts = nmap.items.filter((i) => i.kind === "attachment");
    const img = atts.find((i) => i.title.startsWith("Image"));
    const pdf = atts.find((i) => i.title.startsWith("PDF"));
    check(img && pdf && atts.every((a) => a.parentId === quotesApi), `attachments: the image and the PDF of Quotes API are map items under it (${atts.map((a) => a.title)})`);
    check(treeMcp19.control.fileRequests === 2, `attachments: the app downloaded both files by plain code (${treeMcp19.control.fileRequests})`);
    const imgText = (await tool(srv, "get_page", { id: `${nmap.id}/${img?.id}` }))?.text ?? "";
    const pdfText = (await tool(srv, "get_page", { id: `${nmap.id}/${pdf?.id}` }))?.text ?? "";
    check(/ZETA\s*4821/i.test(imgText), `attachments: the agent read the image; its searchable text has the code in the picture (${JSON.stringify(imgText.slice(0, 200))})`);
    check(/KAPPA\s*3390/i.test(pdfText) && /750/.test(pdfText), `attachments: the agent read the PDF; its searchable text has the PDF's words (${JSON.stringify(pdfText.slice(0, 200))})`);
    check(
      atts.every((a) => a.summary.trim().length > 0 && a.summary.length <= 400 && a.url === tree.urlOf(quotesApi) && a.ingested.by === vicId && a.ingested.model === MODEL.split("/")[1] && /^m[0-9a-f]{40}$/.test(a.contentId) && /^[0-9a-f]{64}$/.test(a.hash)),
      "attachments: each has a short summary, a link back to the page that holds the file, provenance, and a stored copy",
    );
    check((await V.exists(`map-item-${img?.id}`)) && (await V.exists(`map-item-${pdf?.id}`)), "attachments: both show as rows in the map");
    await V.click(`map-item-${img.id}`);
    await V.until((s) => s.contextMaps.openItem?.[1] === img.id, 5000, "image row open");
    await V.reveal(`map-${nmap.id}`);
    await V.snapTo(shots, "map-attachments.png");
    await V.click(`map-item-${img.id}`);
    const vToken = tokenOf(dataV);
    const jobText = JSON.stringify((await mcp(vToken, "t3_thread_read", { threadId: v.contextMaps.jobThreads[0], limit: 50 }))?.result?.structuredContent?.items ?? []);
    const at = jobText.indexOf("You run one job of the CollabCore ingest skill");
    check(
      at >= 0 && jobText.includes("The job `read-items` follows them") && jobText.includes("# CollabCore ingest") && jobText.includes("CollabCore holds no source keys"),
      `skill: the helper thread's prompt opens with the shipped SKILL.md and names the read-items job (${JSON.stringify(jobText.slice(Math.max(0, at), at + 300) || jobText.slice(0, 600))})`,
    );

    check(
      !/KAPPA|ZETA|4821|3390/.test(tree.render(quotesApi)) && !/KAPPA|ZETA|4821|3390/.test(jobText),
      "attachments: the two codes exist only in the PDF bytes and the PNG pixels, not in the page text or the job prompt, so the agent read the files",
    );

    console.log("scenario 19: a changed page whose re-read fails keeps its attachments, marked stale");
    const attIds = [img.id, pdf.id];
    const oldAtt = Object.fromEntries(atts.map((a) => [a.id, a]));
    const oldEdited = pageItems.find((i) => i.id === quotesApi).editedAt;
    tree.editPage(quotesApi, "OpenAPI notes for the Quotes service, edited. UNIQUE_QUOTES_API_V2");
    writeFileSync(failFile, quotesApi);
    await V.click("view-context");
    await V.click(`map-refresh-${nmap.id}`);
    v = await V.until((s) => (s.contextMaps.stale?.[nmap.id]?.length ?? 0) > 0 && Object.keys(s.contextMaps.busy).length === 0, 120000, "refresh with a failed read");
    let n2 = mapBy(v, "Notion");
    check(
      attIds.every((id) => n2.items.find((i) => i.id === id)?.summary === oldAtt[id].summary) && n2.items.find((i) => i.id === quotesApi)?.editedAt === oldEdited,
      "stale: the page and both attachments stay on the map as they were when the re-read fails",
    );
    check([quotesApi, ...attIds].every((id) => v.contextMaps.stale[nmap.id].includes(id)) && /not summarised/.test(v.contextMaps.errors[nmap.id] ?? ""), `stale: they are marked stale and the card says the read failed (${JSON.stringify(v.contextMaps.stale)})`);
    check((await V.exists(`map-stale-${img.id}`)) && /ZETA\s*4821/i.test((await tool(srv, "get_page", { id: `${nmap.id}/${img.id}` }))?.text ?? ""), "stale: the row shows \"Out of date\" and the old attachment text is still fetchable");
    await V.reveal(`map-stale-${img.id}`);
    await V.snapTo(shots, "map-stale.png");
    writeFileSync(failFile, "");
    await V.click(`map-refresh-${nmap.id}`);
    v = await V.until((s) => !s.contextMaps.stale?.[nmap.id] && Object.keys(s.contextMaps.busy).length === 0 && mapBy(s, "Notion")?.items.find((i) => i.id === quotesApi)?.editedAt === tree.get(quotesApi).editedAt, 10 * 60000, "refresh that reads the page again");
    n2 = mapBy(v, "Notion");
    check(noErrors(v) && attIds.every((id) => n2.items.some((i) => i.id === id && i.kind === "attachment")) && !(await V.exists(`map-stale-${img.id}`)), "stale: the next refresh reads the page and its attachments again, keeps their ids, and clears the mark");

    console.log("scenario 19: a Google Drive folder map through the app's own Drive connection");
    driveMcp19.control.resetCounts();
    const driveWant = drive.list().filter((f) => f.mimeType === drive.FOLDER || f.mimeType === drive.GDOC);
    v = await buildMap(V, drive.rootUrl, (s) => mapBy(s, "Google Drive")?.items.length === driveWant.length, "Drive map built");
    check(noErrors(v), `gdrive: the Drive map built with no error ${JSON.stringify(v.contextMaps.errors)}`);
    const dmap = mapBy(v, "Google Drive");
    check(
      dmap.title === "Mobile app specs" && driveWant.every((f) => dmap.items.find((i) => i.id === f.id)?.parentId === f.parentId && dmap.items.find((i) => i.id === f.id).title === f.title && dmap.items.find((i) => i.id === f.id).url === f.url),
      `gdrive: a Drive folder became one map with its folders and Docs in the same tree (${dmap.items.length} items)`,
    );
    check(!dmap.items.some((i) => i.title === "Pricing sheet"), "gdrive: a file that is not a Google Doc is left out");
    const dt = driveMcp19.control.stats.perTool;
    check(dt.get_file_metadata === 1 && dt.search_files === 3 && dt.read_file_content === 3, `gdrive: plain code listed folders with search_files ('<id>' in parents, following nextPageToken) and read each Doc with read_file_content (${JSON.stringify(dt)})`);
    check(
      dmap.items.every((i) => i.editedAt === drive.get(i.id).modifiedTime && i.summary.trim().length > 0 && i.ingested.by === vicId && i.ingested.model === MODEL.split("/")[1]),
      "gdrive: every item has the Drive modified time, a summary and provenance",
    );
    const signupId = driveWant.find((f) => f.title === "Sign-up flow").id;
    check((await tool(srv, "get_page", { id: `${dmap.id}/${signupId}` }))?.text === drive.get(signupId).content, "gdrive: get_page returns the Doc's full text");
    check(dmap.items.find((i) => i.id === signupId).contracts.includes("POST /signup"), "gdrive: the Doc's contract names are read like a Notion page's");

    console.log("scenario 19: the shipped ingest skill on the pull server");
    const listed = (await rpc(srv, "tools/list", {})).body?.result?.tools?.map((t) => t.name) ?? [];
    const skill = await tool(srv, "get_ingest_skill", {});
    const skillFile = (f) => readFileSync(path.join(ROOT, "skills/collabcore-ingest", f), "utf8");
    check(
      listed.includes("get_ingest_skill") && skill?.skill === skillFile("SKILL.md") && skill.schema === skillFile("schema.md") && ["list-tree", "read-items", "describe-frames", "collect-asks", "link-answers"].every((j) => skill.jobs?.[j] === skillFile(`jobs/${j}.md`)),
      "skill: get_ingest_skill returns SKILL.md, schema.md and the five job files as shipped",
    );

    console.log("scenario 19: a real agent reads a page and the spec through the pull server");
    const signupCard = await newCard(V, "Sign-up work", "Build the sign-up flow");
    await V.click("spec-edit");
    await V.type("in-spec", "Sign-up uses a one-time code. Codes last 10 minutes.");
    await V.click("spec-save");
    await V.until((s) => s.cards.find((c) => c.id === signupCard)?.spec, 10000, "spec saved");
    const cfgFile = path.join(tmp, "l3-mcp.json");
    writeFileSync(cfgFile, JSON.stringify({ mcpServers: { collabcore: { type: "http", url: srv.url, headers: { Authorization: `Bearer ${srv.token}` } } } }));
    const calls0 = (await V.state()).contextMaps.pullCalls.length;
    const pageRef = `${dmap.id}/${signupId}`;
    const ask = `Use the collabcore MCP tools. Call get_page with id "${pageRef}". Then call get_spec with cardId "${signupCard}". Reply with exactly two lines: the line of the page text that contains UNIQUE_DRIVE_SIGNUP, then the spec text. Copy both exactly.`;
    let agentOut = "";
    try {
      agentOut = execFileSync("claude", ["-p", "--model", "claude-haiku-5-5", "--strict-mcp-config", "--mcp-config", cfgFile, "--allowedTools", "mcp__collabcore__get_page,mcp__collabcore__get_spec", "--no-session-persistence"], { cwd: tmp, input: ask, encoding: "utf8", timeout: 300000 });
    } catch (e) {
      agentOut = `claude failed: ${e.message} ${e.stdout ?? ""}`;
    }
    const seen = (await V.state()).contextMaps.pullCalls.slice(calls0);
    check(seen.includes(`get_page ${pageRef}`) && seen.includes(`get_spec ${signupCard}`), `pull: the pull server saw a real agent (claude -p, claude-haiku-5-5) call get_page and get_spec (${JSON.stringify(seen)})`);
    check(agentOut.includes("UNIQUE_DRIVE_SIGNUP_V1") && agentOut.includes("Codes last 10 minutes"), `pull: the agent's answer holds the page text and the spec (${JSON.stringify(agentOut.trim().slice(0, 300))})`);

    console.log("scenario 19: the pull-register button, against a stand-in T3 Code");
    await V.click("share-link");
    const link = (await V.state()).clipboard;
    await firstRun(X, "Xan");
    await X.type("in-link", link);
    await X.click("join-board");
    let x = await X.until((s) => s.screen === "board" && s.live && s.boardProject === "No project" && s.contextMaps.maps.length === 2, 30000, "Xan joined and sees the maps");
    const noProject = (await mcp(vToken, "t3_project_list", { limit: 100 }))?.result?.structuredContent?.projects?.find((p) => p.title === "No project");
    await X.click("view-context");
    await X.click("pull-register");
    x = await X.until((s) => s.contextMaps.registered, 15000, "registered");
    const updates = () => fakeT319.control.calls.filter((c) => c.name === "t3_mcp_server_update");
    const reg = updates().at(-1)?.arguments;
    check(
      reg?.name === "collabcore" && reg.projectId === noProject?.id && reg.server?.url === x.contextMaps.pullServer.url && reg.server?.headers?.Authorization === `Bearer ${x.contextMaps.pullServer.token}` && Object.keys(reg).sort().join() === "name,projectId,server",
      `pull-register: the button sends t3_mcp_server_update with the board's project, the name "collabcore", and this app's pull server URL and token (${JSON.stringify(reg && { ...reg, server: { ...reg.server, headers: "…" } })})`,
    );
    await X.snapTo(shots, "pull-registered.png");
    await X.click("pull-unregister");
    await X.until((s) => !s.contextMaps.registered, 15000, "unregistered");
    check(updates().at(-1)?.arguments?.server === null, "pull-register: Stop sends the same call with server null");
    fakeT319.control.refuseServerUpdate = true;
    await X.click("pull-register");
    x = await X.until((s) => s.toast?.includes("full-access"), 15000, "refusal shown");
    check(!x.contextMaps.registered && x.toast.startsWith("T3 Code said no"), `pull-register: T3 Code's refusal for a caller without full access shows plainly and nothing is marked registered (${x.toast})`);

    console.log("scenario 19: the item cap shows on the map card");
    await firstRun(W, "Wyn");
    await storedBoard(W, `Cap board ${TAG}`);
    await connectT3(W);
    await connectSource(W, "ctx-menu-notion", treeMcp19, "notion");
    let w = await buildMap(W, tree.rootUrl, (s) => s.contextMaps.maps[0]?.items.length > 0, "capped map built");
    check(noErrors(w), `cap: the capped map built with no error ${JSON.stringify(w.contextMaps.errors)}`);
    const cmap = w.contextMaps.maps[0];
    check(
      cmap.items.filter((i) => i.kind === "page").length === 3 && JSON.stringify(w.contextMaps.cut[cmap.id]) === "[3,6]",
      `cap: with the cap at 3 (test build), the crawl kept 3 pages and counted 6 seen (${JSON.stringify(w.contextMaps.cut)}; items ${JSON.stringify(cmap.items.map((i) => i.kind))})`,
    );
    check(await W.exists(`map-cut-${cmap.id}`), "cap: the map card shows the line \"Map stopped at 3 of 6+ pages\"");
    await W.reveal(`map-cut-${cmap.id}`);
    await W.snapTo(shots, "map-cut.png");

    v = await V.state();
    w = await W.state();
    const archErr =
      (await waitFor(async () => ((await archivedIn(dataV, v.contextMaps.jobThreads)) === null && (await archivedIn(dataW, w.contextMaps.jobThreads)) === null ? "ok" : null), 30000, "helper threads archived").catch(() => null)) ??
      `${await archivedIn(dataV, v.contextMaps.jobThreads)} ${await archivedIn(dataW, w.contextMaps.jobThreads)}`;
    check(archErr === "ok", `lane 3: all ${v.contextMaps.jobThreads.length + w.contextMaps.jobThreads.length} helper threads are archived (${archErr})`);
  }

  // ---- Scenario 18 (lane 2: room, trust): two machines join one board from a share link; a copied identity is refused;
  // attach and launch follow the board's T3 Code project. The Figma region routing, get_frame for another member and the
  // offline source owner checks run inside scenario 15, which already builds the Figma frame map they need. ----
  if (runs(18)) {
    const dataA = path.join(tmp, "l2-ada");
    const dataB = path.join(tmp, "l2-ben");
    const dataC = path.join(tmp, "l2-copy");
    extraDirs.push(dataA, dataB, dataC);
    const A = new App("A18", dataA, { COLLABCORE_ROOM_URL: roomUrl });
    const B = new App("B18", dataB, { COLLABCORE_ROOM_URL: roomUrl, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
    apps.push(A, B);
    A.start();
    B.start();

    console.log("scenario 18: a second machine joins from the share link with no setup");
    await A.until((s) => s.screen === "name", 20000, "first run");
    await A.type("in-name", "Ada");
    await A.click("continue");
    await A.until((s) => s.screen === "pick", 5000, "pick a board");
    await A.type("in-board", `Lane 2 board ${TAG}`);
    await A.click("sharing-opt-none");
    await A.click("create-board");
    let a = await A.until((s) => s.screen === "board" && s.live, 20000, "board open");
    await A.click("share-link");
    const link = (await A.state()).clipboard;
    await B.until((s) => s.screen === "name", 20000, "first run");
    await B.type("in-name", "Ben");
    await B.click("continue");
    await B.until((s) => s.screen === "pick", 5000, "pick a board");
    await B.type("in-link", link);
    await B.click("join-board");
    let b = await B.until((s) => s.screen === "board" && s.live, 20000, "Ben joined");
    a = await A.until((s) => s.online.includes("Ben"), 10000, "Ada sees Ben online");
    const secretOf = (dir) => readFileSync(path.join(dir, "member-secret"), "utf8");
    const modeOf = (dir) => statSync(path.join(dir, "member-secret")).mode & 0o777;
    check(
      a.me.id !== b.me.id && /^[A-Za-z0-9_-]{43}$/.test(secretOf(dataA)) && /^[A-Za-z0-9_-]{43}$/.test(secretOf(dataB)) && secretOf(dataA) !== secretOf(dataB) &&
        modeOf(dataA) === 0o600 && modeOf(dataB) === 0o600 && b.boardOwner === "Ada",
      "identity: each install makes its own member secret (0600) in its own data folder and joins as its own member",
    );
    const adaCard = await newCard(A, `Ada card ${TAG}`, "Built on machine one");
    b = await B.until((s) => B.card(s, `Ada card ${TAG}`)?.owner === "Ada", 15000, "Ben sees Ada's card");
    const benCard = await newCard(B, `Ben card ${TAG}`, "Built on machine two");
    a = await A.until((s) => A.card(s, `Ben card ${TAG}`)?.owner === "Ben", 15000, "Ada sees Ben's card");
    check(B.card(b, `Ada card ${TAG}`).goal === "Built on machine one" && A.card(a, `Ben card ${TAG}`).goal === "Built on machine two", "join: two machines on one board from a share link see each other's cards live");

    console.log("scenario 18: a copied identity is refused, visibly");
    mkdirSync(dataC, { recursive: true });
    copyFileSync(path.join(dataA, "identity.json"), path.join(dataC, "identity.json"));
    const C = new App("C18", dataC, { COLLABCORE_ROOM_URL: roomUrl, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
    apps.push(C);
    C.start();
    let cs = await C.until((s) => s.screen === "pick" && s.me?.id === a.me.id, 20000, "copy starts as Ada");
    await C.type("in-link", link);
    await C.click("join-board");
    cs = await C.until((s) => s.memberRefused, 20000, "copy refused");
    const shown = await C.exists("room-unreachable-msg");
    await C.snapTo(SHOTS ? path.join(SHOTS, "lane2") : null, "identity-refused.png", true);
    await sleep(3000);
    cs = await C.state();
    a = await A.state();
    check(
      shown && /another install already joined it with your member id/.test(cs.roomError ?? "") && !cs.live && cs.lastRefused?.op === "hello" &&
        secretOf(dataC) !== secretOf(dataA) && a.live && A.card(a, `Ada card ${TAG}`) && a.online.filter((n) => n === "Ada").length === 1,
      "identity: an install with a copied member id but its own secret is refused; it says so on screen and stops trying, and Ada's board is untouched",
    );
    await C.stop();

    console.log("scenario 18: attach and launch follow the board's T3 Code project");
    a = await connectT3(A);
    a = await A.until((s) => s.threads > 0, 20000, "T3 Code threads loaded");
    const byProject = Object.entries(a.threadProjects).filter(([name]) => a.projects.includes(name)).sort((x, y) => y[1] - x[1]);
    check(Object.keys(a.threadProjects).length >= 2 && byProject.length >= 1, `attach filter: T3 Code has threads in more than one project, so the filter has work to do (${Object.keys(a.threadProjects).length} projects with threads)`);
    const [project] = byProject[0];
    await A.click("board-project-change");
    await A.click(`board-project-opt-${a.projects.indexOf(project)}`);
    a = await A.until((s) => s.boardProject === project, 10000, "board project set");
    b = await B.until((s) => s.boardProject === project, 10000, "Ben sees the board project");
    check(
      JSON.stringify(Object.keys(a.attachThreadProjects)) === JSON.stringify([project]) && a.attachThreads === a.threadProjects[project] && a.attachThreads < a.threads &&
        JSON.stringify(a.launchProjects) === JSON.stringify([project]) && a.chosenProject === project && JSON.stringify(b.launchProjects) === JSON.stringify([project]),
      `attach filter: with a board project, Attach lists only that project's ${a.attachThreads} of ${a.threads} threads and Launch offers only that project`,
    );
    await A.click(`rail-${adaCard}`);
    await A.until((s) => s.selected === adaCard, 5000, "Ada's card selected");
    await A.click("tab-attach");
    check((await A.exists("thread-0")) && (await A.exists("board-project-fixed")) === false, "attach filter: the Attach tab of Ada's card shows the project's threads");
    await A.click("tab-launch");
    check(await A.exists("board-project-fixed"), "attach filter: the Launch tab names the board's project and gives no other choice");

    console.log("scenario 18: an edit on one machine shows on the other");
    await A.click("drop");
    await A.click("drop-confirm");
    b = await B.until((s) => B.card(s, `Ada card ${TAG}`)?.status === "Dropped", 15000, "Ben sees the dropped card");
    check(!!benCard, "join: Ada drops her card on machine one and Ben sees it dropped on machine two");

    console.log("scenario 18: a member who lost their member secret is refused until the board owner resets them");
    const benId = b.me.id;
    const roomId = b.savedRooms[0].id;
    const benOldSecret = secretOf(dataB);
    await B.stop();
    rmSync(path.join(dataB, "member-secret"));
    const B2 = new App("B18b", dataB, { COLLABCORE_ROOM_URL: roomUrl, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
    apps.push(B2);
    B2.start();
    let b2 = await B2.until((s) => s.memberRefused || s.screen === "pick", 20000, "Ben's new install starts");
    if (!b2.memberRefused) await B2.click(`saved-board-${roomId}`);
    b2 = await B2.until((s) => s.memberRefused, 20000, "Ben's new install is refused");
    const askOwner = (await B2.exists("room-unreachable-msg")) && /Ask the board owner to reset your identity/.test(b2.roomError ?? "");
    await B2.click(`saved-board-${roomId}`);
    await sleep(2000);
    b2 = await B2.state();
    const stillRefused = b2.memberRefused && !b2.live;
    await A.click(`reset-identity-${benId}`);
    await B2.click(`saved-board-${roomId}`);
    b2 = await B2.until((s) => s.screen === "board" && s.live, 20000, "Ben rejoins after the reset");
    a = await A.until((s) => s.online.includes("Ben"), 10000, "Ada sees Ben back");
    check(
      askOwner && stillRefused && b2.me.id === benId && !b2.memberRefused && secretOf(dataB) !== benOldSecret && /^[A-Za-z0-9_-]{43}$/.test(secretOf(dataB)) &&
        B2.card(b2, `Ben card ${TAG}`)?.owner === "Ben",
      "identity reset: a member whose member secret is lost is refused and told to ask the board owner; a retry stays refused; after Ada's Reset identity the same member rejoins with a new secret",
    );
    await B2.stop();
  }

  // ---- Scenario 17 (handoff): PR files read with git from the PR's repo, collision notices in both inboxes, and the
  // shared spec resent to threads that launched with an older version. Pia (P) leads alone with T3 Code. Two real
  // threads; the test build stands in for their linked PRs (COLLABCORE_TEST_PRS: thread id -> T3 Code PR entries) and
  // their worktrees (COLLABCORE_TEST_WORKTREES). The PR repo is a local bare repo at a ".../github.com/acme/shop.git"
  // path that holds GitHub-style refs/pull/N/head refs. REAL_PR=owner/repo#N@base adds a read of a real public GitHub PR.
  if (runs(17)) {
    const shots = SHOTS ? path.join(SHOTS, "handoff") : null;
    const dataP = path.join(tmp, "h-pia");
    extraDirs.push(dataP);
    const worktreesFile = path.join(tmp, "h-worktrees.json");
    const prsFile = path.join(tmp, "h-prs.json");
    writeFileSync(worktreesFile, "{}");
    writeFileSync(prsFile, "{}");
    const P = new App("P", dataP, { COLLABCORE_ROOM_URL: roomUrl, COLLABCORE_TEST_WORKTREES: worktreesFile, COLLABCORE_TEST_PRS: prsFile });
    apps.push(P);
    P.start();
    const cardOf = (s, id) => s.cards.find((c) => c.id === id);
    const select = async (id) => {
      await P.click(`rail-${id}`);
      await P.until((s) => s.selected === id, 5000, `${id} selected`);
    };
    const snap = async (id, file) => {
      if (id) await P.reveal(id);
      await P.snapTo(shots, file, true);
    };
    const pToken = () => JSON.parse(readFileSync(path.join(dataP, "auth.json"), "utf8")).tokens.access_token;
    const threadText = async (threadId) => JSON.stringify((await mcp(pToken(), "t3_thread_read", { threadId, limit: 50 }))?.result?.structuredContent?.items ?? []);
    const git = (dir, ...args) => execFileSync("git", ["-C", dir, "-c", "user.name=e2e", "-c", "user.email=e2e@example.com", ...args], { encoding: "utf8" });
    const put = (dir, file, text) => {
      mkdirSync(path.dirname(path.join(dir, file)), { recursive: true });
      writeFileSync(path.join(dir, file), text);
    };

    console.log("scenario 17 setup: a PR repo with two open PRs that both change src/price.ts");
    const seed = path.join(tmp, "h-seed");
    mkdirSync(seed);
    git(seed, "init", "-q", "-b", "main");
    for (const f of ["src/price.ts", "src/cart.ts", "src/checkout.ts", "README.md"]) put(seed, f, "base\n");
    git(seed, "add", ".");
    git(seed, "commit", "-q", "-m", "base");
    const branch = (name, files) => {
      git(seed, "checkout", "-q", "-b", name, "main");
      for (const f of files) put(seed, f, `${name}\n`);
      git(seed, "add", ".");
      git(seed, "commit", "-q", "-m", name);
    };
    branch("cart-pr", ["src/price.ts", "src/cart.ts"]);
    branch("checkout-pr", ["src/price.ts", "src/checkout.ts"]);
    git(seed, "checkout", "-q", "main");
    put(seed, "docs/later.md", "main moved on\n");
    git(seed, "add", ".");
    git(seed, "commit", "-q", "-m", "main moves on after both branches");
    const bare = path.join(tmp, "h-host", "github.com", "acme", "shop.git");
    mkdirSync(bare, { recursive: true });
    git(bare, "init", "-q", "--bare", "-b", "main");
    git(seed, "push", "-q", bare, "main", "cart-pr:refs/pull/7/head", "checkout-pr:refs/pull/8/head");
    const clone = (name) => {
      const dir = path.join(tmp, name);
      execFileSync("git", ["clone", "-q", bare, dir]);
      return dir;
    };
    const cartDir = clone("h-cart");
    const checkoutDir = clone("h-checkout");

    await P.until((s) => s.screen === "name", 20000, "first run");
    await P.type("in-name", "Pia");
    await P.click("continue");
    await P.until((s) => s.screen === "pick", 5000, "pick a board");
    await P.type("in-board", `Handoff board ${TAG}`);
    await P.click("sharing-opt-none");
    await P.click("create-board");
    await P.until((s) => s.screen === "board" && s.live, 20000, "board open");
    await connectT3(P);
    const root = await newCard(P, "Shop", "Sell things");
    await P.click("spec-edit");
    await P.type("in-spec", "Prices are integers in cents.");
    await P.click("spec-save");
    await P.until((s) => cardOf(s, root)?.spec?.version === 1, 10000, "spec v1");
    const cart = await newCard(P, "Cart", "Reply with the single word OK.", { parent: root });
    const checkout = await newCard(P, "Checkout", "Reply with the single word OK.", { parent: root });
    writeFileSync(worktreesFile, JSON.stringify({ [cart]: cartDir, [checkout]: checkoutDir }));
    const launchOn = async (cardId) => {
      await select(cardId);
      await P.click("pick-project");
      await P.click(`project-opt-${(await P.state()).projects.indexOf("No project")}`);
      await P.click("pick-model");
      await P.click(`model-opt-${(await P.state()).modelKeys.indexOf(MODEL)}`);
      await P.click("launch");
      const x = await P.until((y) => cardOf(y, cardId)?.threadId, 30000, `${cardId} launched`);
      const threadId = cardOf(x, cardId).threadId;
      extraThreadsToArchive.push({ dataDir: dataP, threadId });
      return threadId;
    };
    const cartThread = await launchOn(cart);
    const checkoutThread = await launchOn(checkout);
    let p = await P.until((s) => cardOf(s, cart)?.specSent === 1 && cardOf(s, checkout)?.specSent === 1, 10000, "spec version recorded at launch");
    check(cardOf(p, cart).specBehind === null && cardOf(p, root).specSent === null, "spec: each launched thread records the spec version it got (v1); the unlaunched root records none");

    console.log("scenario 17: real PR files, read with git from the PR's repo");
    const pr = (number, state, title) => ({ host: "github.com", repository: "acme/shop", number, url: `https://github.com/acme/shop/pull/${number}`, state, title, baseBranch: "main" });
    const prs = { [cartThread]: [pr(7, "open", "Cart prices")], [checkoutThread]: [pr(8, "open", "Checkout prices")] };
    writeFileSync(prsFile, JSON.stringify(prs));
    p = await P.until((s) => cardOf(s, cart)?.prFiles[0]?.files.length > 0 && cardOf(s, checkout)?.prFiles[0]?.files.length > 0, 120000, "PR files read");
    check(
      JSON.stringify(cardOf(p, cart).prFiles[0].files) === '["src/cart.ts","src/price.ts"]' && JSON.stringify(cardOf(p, checkout).prFiles[0].files) === '["src/checkout.ts","src/price.ts"]',
      `PR files: each open PR's changed files come from its repo, base...head, without main's later commit (${JSON.stringify([cardOf(p, cart).prFiles, cardOf(p, checkout).prFiles])})`,
    );
    check(cardOf(p, cart).files.length === 0 && cardOf(p, checkout).files.length === 0, "PR files: the worktrees sit on main with no local change, so only the PR files can make a collision");
    check(git(cartDir, "for-each-ref", "refs/pull").trim() === "" && !existsSync(path.join(cartDir, ".git", "FETCH_HEAD")), "PR files: the fetch adds objects only (no refs/pull ref and no FETCH_HEAD in the worktree)");

    console.log("scenario 17: both cards warn, in the panel and as an inbox notice");
    p = await P.until((s) => cardOf(s, cart)?.collisions.length === 1 && cardOf(s, checkout)?.collisions.length === 1, 30000, "collision from PR files");
    check(
      cardOf(p, cart).collisions[0].with === "Checkout" && cardOf(p, checkout).collisions[0].with === "Cart" && cardOf(p, cart).collisions[0].files.join() === "src/price.ts" && cardOf(p, checkout).collisions[0].files.join() === "src/price.ts",
      "collision: two open PRs that change src/price.ts warn on both cards, each naming the other branch and the shared file",
    );
    for (const id of [cart, checkout]) {
      await select(id);
      check((await P.exists("notice-collision-0")) && (await P.exists("collision-0")), `collision: ${id === cart ? "Cart" : "Checkout"} shows the warning in its panel and as a notice in its inbox`);
    }
    await snap("notice-collision-0", "collision-inbox.png");
    await P.click("view-map");
    await snap(null, "collision-map.png");

    prs[checkoutThread] = [pr(8, "merged", "Checkout prices")];
    writeFileSync(prsFile, JSON.stringify(prs));
    p = await P.until((s) => cardOf(s, cart)?.collisions.length === 0 && cardOf(s, checkout)?.collisions.length === 0, 60000, "collision clears after the merge");
    await select(cart);
    check(!(await P.exists("notice-collision-0")) && !(await P.exists("collision-0")) && cardOf(p, checkout).prFiles[0].state === "merged", "collision: the warning and the inbox notice clear once one PR merges");

    if (process.env.REAL_PR) {
      const m = /^([^/#]+)\/([^#]+)#(\d+)@(.+)$/.exec(process.env.REAL_PR);
      check(!!m, `REAL_PR is owner/repo#N@base (${process.env.REAL_PR})`);
      const [, owner, repo, num, base] = m;
      const empty = path.join(tmp, "h-real");
      mkdirSync(empty);
      git(empty, "init", "-q");
      writeFileSync(worktreesFile, JSON.stringify({ [cart]: cartDir, [checkout]: empty }));
      prs[checkoutThread] = [{ host: "github.com", repository: `${owner}/${repo}`, number: Number(num), url: `https://github.com/${owner}/${repo}/pull/${num}`, state: "open", title: "real", baseBranch: base }];
      writeFileSync(prsFile, JSON.stringify(prs));
      const want = (await (await fetch(`https://api.github.com/repos/${owner}/${repo}/pulls/${num}/files?per_page=100`)).json()).map((f) => f.filename).sort();
      p = await P.until((s) => cardOf(s, checkout)?.prFiles[0]?.number === Number(num) && cardOf(s, checkout).prFiles[0].files.length > 0, 120000, "real PR files");
      check(JSON.stringify(cardOf(p, checkout).prFiles[0].files) === JSON.stringify(want), `real PR: ${owner}/${repo}#${num} files read with git match GitHub's file list (${JSON.stringify(want)})`);
      prs[checkoutThread] = [pr(8, "merged", "Checkout prices")];
      writeFileSync(prsFile, JSON.stringify(prs));
    }

    console.log("scenario 17: a new spec version, Resend into the thread");
    await select(root);
    await P.click("spec-edit");
    await P.type("in-spec", "Prices are integers in cents. Totals round half up.");
    await P.click("spec-save");
    p = await P.until((s) => cardOf(s, root)?.spec?.version === 2 && cardOf(s, cart)?.specBehind === 2 && cardOf(s, checkout)?.specBehind === 2, 10000, "spec v2, both threads behind");
    check(cardOf(p, root).specBehind === null, "spec: both launched branches are behind on v2; the unlaunched root gets no notice");
    await P.click("view-map");
    check((await P.exists(`badge-spec-${cart}`)) && (await P.exists(`badge-spec-${checkout}`)), "spec: the map shows 'Spec changed to v2' on both launched cards");
    await select(cart);
    check((await P.exists(`notice-spec-${cart}`)) && (await P.exists(`spec-resend-${cart}`)), "spec: the card's inbox has the 'Spec changed to v2' notice with Resend");
    await snap(`notice-spec-${cart}`, "spec-changed-inbox.png");
    await P.click(`spec-resend-${cart}`);
    p = await P.until((s) => cardOf(s, cart)?.specSent === 2 && cardOf(s, cart).specBehind === null, 30000, "spec resent");
    const sent = await waitFor(async () => {
      const t = await threadText(cartThread);
      return t.includes("Shared spec changed to v2") && t.includes("Totals round half up.") ? t : null;
    }, 30000, "the new spec in the thread");
    check(!!sent, "spec: Resend sends the new spec into the card's T3 Code thread and records v2");
    check(!(await P.exists(`notice-spec-${cart}`)) && cardOf(p, checkout).specBehind === 2, "spec: the notice goes on the resent card; the other card still has its notice until its builder resends");
    await select(checkout);
    check(await P.exists(`notice-spec-${checkout}`), "spec: the card not yet resent still shows the notice");
  }

  // ---- Scenario 20 (CollabCore phase 4, ledger scenarios of section 11): every attachment is read, a partial answer
  // stays open for what is left, a Linear ticket that disagrees with the design, and a member who leaves. Max is the lead
  // (no T3 Code); Lea connects T3 Code, Figma and Linear; Ola drives the Underwriting branch and then leaves. ----
  if (runs(20)) {
    figmaMcp20 = await startFakeMcpServer({ mode: "figma" });
    linearMcp20 = await startFakeMcpServer({ mode: "linear" });
    const fig = figmaMcp20.control.figma;
    const lin = linearMcp20.control.linear;
    const shots = SHOTS ? path.join(SHOTS, "ledger20") : null;
    const [dataL, dataM, dataO] = ["p20-lea", "p20-max", "p20-ola"].map((d) => path.join(tmp, d));
    extraDirs.push(dataL, dataM, dataO);
    const L = new App("L20", dataL, { COLLABCORE_ROOM_URL: roomUrl, COLLABCORE_MCP_FIGMA_URL: figmaMcp20.url, COLLABCORE_MCP_LINEAR_URL: linearMcp20.url });
    const M = new App("M20", dataM, { COLLABCORE_ROOM_URL: roomUrl, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
    const O = new App("O20", dataO, { COLLABCORE_ROOM_URL: roomUrl, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
    apps.push(L, M, O);
    for (const a of [L, M, O]) a.start();
    const pngDims = (b) => (b.length > 24 && b.readUInt32BE(12) === 0x49484452 ? [b.readUInt32BE(16), b.readUInt32BE(20)] : null);
    const figMap = (s) => s.contextMaps.maps.find((m) => m.source === "Figma");
    const regionOf = (s, id) => s.screens.regions.find((r) => r.id === id);
    const items = (s) => s.questions?.items ?? [];
    const item = (s, id) => items(s).find((i) => i.id === id);
    const tickets = (s) => items(s).filter((i) => i.id.startsWith("ql"));
    const lToken = () => JSON.parse(readFileSync(path.join(dataL, "auth.json"), "utf8")).tokens.access_token;
    const snap = async (app, id, file) => {
      if (id) await app.reveal(id);
      await app.snapTo(shots, file);
    };
    const select = async (app, id) => {
      await app.click(`rail-${id}`);
      await app.until((s) => s.selected === id, 5000, `${id} selected`);
    };
    const checkSources = async (app, n) => {
      await app.click("view-questions");
      await app.click("q-check");
      let x = await app.until((y) => y.questions.checks === n && !y.questions.busy, 20 * 60000, `check ${n} of the sources`);
      // The items come back from the room after the check ends: wait until the list holds still for 2 s.
      for (let same = 0, prev = JSON.stringify(x.questions.items), t = Date.now(); same < 4 && Date.now() - t < 30000; ) {
        await new Promise((res) => setTimeout(res, 500));
        x = await app.state();
        const cur = JSON.stringify(x.questions.items);
        same = cur === prev && x.questions.items.length > 0 ? same + 1 : 0;
        prev = cur;
      }
      return x;
    };

    console.log("scenario 20 setup: Max owns a stored board; Lea and Ola join; Lea connects T3 Code, Figma and Linear");
    await M.until((s) => s.screen === "name", 20000, "first run");
    await M.type("in-name", "Max");
    await M.click("continue");
    await M.until((s) => s.screen === "pick", 5000, "pick a board");
    await M.type("in-board", `Ledger board ${TAG}`);
    await M.click("sharing-opt-stored");
    await M.until((s) => s.createSharingMode === "stored", 5000, "stored sharing picked");
    await M.click("create-board");
    await M.until((x) => x.screen === "board" && x.live && x.sharingMode === "stored", 20000, "stored board open");
    await M.click("share-link");
    const boardLink = (await M.state()).clipboard;
    const ids = {};
    for (const [app, name] of [[L, "Lea"], [O, "Ola"]]) {
      await app.until((x) => x.screen === "name", 20000, "first run");
      await app.type("in-name", name);
      await app.click("continue");
      await app.until((x) => x.screen === "pick", 5000, "pick a board");
      await app.type("in-link", boardLink);
      await app.click("join-board");
      ids[name] = (await app.until((x) => x.screen === "board" && x.live, 20000, `${name} joined`)).me.id;
    }
    let l = await connectT3(L);
    // Before any helper thread starts: the helpers run on the plain Claude instance's Haiku, never a "work" instance.
    check(l.questions.model === MODEL, `scenario 20 setup: helper jobs will run on ${MODEL} (${l.questions.model})`);
    await L.until((x) => x.online.includes("Max") && x.online.includes("Ola") && x.boardOwner === "Max", 10000, "everyone online, Max the lead");
    for (const [menu, srv, source] of [["ctx-menu-figma", figmaMcp20, "figma"], ["ctx-menu-linear", linearMcp20, "linear"]]) {
      await L.click("view-context");
      await L.click("board-ctx-add");
      await L.until((x) => x.contextMenu, 5000, "context menu");
      await L.click(menu);
      await L.until((x) => x.sourceConnect?.stage === "signing-in" && x.webview?.current?.startsWith(`${srv.origin}/authorize`), 20000, `${source} sign-in page`);
      await L.webClick("Approve access", false, "source-connect-view");
      l = await L.until((x) => x.connectedSources?.includes(source) && !x.sourceConnect, 20000, `${source} connected`);
      if (l.contextPicker) await L.click("ctx-picker-cancel");
      if ((await L.state()).contextForm) await L.click("ctx-form-cancel");
    }
    check(l.questions.linearConnected === true, "row 5 setup: Lea connects Linear in Context through its MCP server's sign-in (fake server with Linear's tool names)");

    console.log("scenario 20: a Figma map, branches and regions");
    await L.click("map-add");
    await L.until((x) => x.contextMaps.formOpen, 5000, "map form");
    await L.type("in-map-url", fig.fileUrl);
    await L.click("map-build");
    l = await L.until((x) => (figMap(x)?.items.length === 4 && Object.keys(x.contextMaps.busy).length === 0) || Object.keys(x.contextMaps.errors).length > 0, 6 * 60000, "Figma map");
    check(Object.keys(l.contextMaps.errors).length === 0, `scenario 20 setup: map built (${JSON.stringify(l.contextMaps.errors)})`);
    const figMapId = figMap(l).id;
    const root = await newCard(L, "Quote app", "Ship the quote app");
    const quote = await newCard(L, "Quotation", "Build the quotation box", { parent: root });
    const under = await newCard(L, "Underwriting", "Build the underwriting panel", { parent: root, assignee: ids.Ola });
    await L.click("view-screens");
    const regionFor = async (frame, rect, label, card) => {
      await L.click(`screen-frame-${figMapId}-${frame}`);
      let s = await L.until((x) => x.screens.frame === `${figMapId}/${frame}` && x.screens.imageRect, 10000, `frame ${frame} on the canvas`);
      const [ix, iy, iw, ih] = s.screens.imageRect;
      const n = s.screens.regions.length;
      await L.cmd(`drag ${ix + rect[0] * iw} ${iy + rect[1] * ih} ${ix + rect[2] * iw} ${iy + rect[3] * ih}`);
      s = await L.until((x) => x.screens.regions.length === n + 1 && x.screens.editor, 10000, "region drawn");
      const id = s.screens.editor.id;
      await L.type("in-region-label", label);
      await L.click("region-card-pick");
      await L.click(`region-card-${card}`);
      await L.click("region-save");
      await L.until((x) => regionOf(x, id)?.cardId === card, 10000, `${label} region saved`);
      return id;
    };
    const quoteRegion = await regionFor("1:10", [0.05, 0.05, 0.95, 0.6], "Quotation", quote);
    const underRegion = await regionFor("1:11", [0.05, 0.05, 0.95, 0.9], "Underwriting", under);

    console.log("scenario 20: the sources: a Figma comment, two email threads, two Linear tickets");
    const frameUrl = (node) => `${fig.fileUrl}?node-id=${node.replace(":", "-")}`;
    const eng1 = lin.addIssue({ title: "Round the corners of the Get quote button", figmaUrl: frameUrl("1:10") });
    lin.close(eng1);
    const eng2 = lin.addIssue({ title: "Add the employer field to driver details", figmaUrl: frameUrl("1:11") });
    const fcx = fig.addComment({ nodeId: "1:12", author: "Dana Reyes", message: "Should the quote summary show the excess amount?", at: "2026-12-14T10:00:00Z" });
    const { files: eml, pngs } = makeAttachmentEmails(path.join(tmp, "p20-eml"));
    for (const f of [eml.shots, eml.partial]) check((await L.cmd(`add-email ${f}`)).ok, `email file added: ${path.basename(f)}`);

    console.log("scenario 20: check sources");
    const t0 = Date.now();
    l = await checkSources(L, 1);
    console.log(`  checked in ${Math.round((Date.now() - t0) / 1000)} s; error: ${l.questions.error}`);
    check(!l.questions.error, `scenario 20: the check ran without an error (${l.questions.error})`);

    // Row 1: every attachment read; the answer is in the second one, which is the proof.
    const atts = l.questions.attachments.filter((a) => a.id.startsWith("email:shots-1@example.com@"));
    check(
      atts.length === 2 && atts.every((a) => a.file && a.text.length > 0) && /logo colou?r stays blue/i.test(atts.find((a) => a.id.endsWith("@1")).text.replace(/\s+/g, " ")) && /excess amount/i.test(atts.find((a) => a.id.endsWith("@2")).text),
      `row 1 [model vision]: both screenshots of one email are read into searchable text and a summary, each linked to its file (${JSON.stringify(atts.map((a) => [a.id, a.text.slice(0, 60), a.summary.slice(0, 60)]))})`,
    );
    const ex = items(l).find((i) => i.ask.url === `${frameUrl("1:12")}#${fcx}`);
    check(
      ex && ex.state === "answered" && ex.answer.ref === "shots-1@example.com in summary-notes.eml" && /excess amount/i.test(ex.answer.attachment?.text ?? "") && !/logo/i.test(ex.answer.attachment?.text ?? "") &&
        JSON.stringify(ex.answer.cropSize) === JSON.stringify(pngDims(pngs.second)) && JSON.stringify(pngDims(pngs.first)) !== JSON.stringify(pngDims(pngs.second)),
      `row 1 [model vision + link]: an answer found only in the SECOND screenshot of an email closes the Figma comment, with that screenshot and its text as proof (${JSON.stringify(ex && { state: ex.state, a: ex.answer })})`,
    );
    // Partial answer (section 10): the older question stays open for the part that is left.
    const cover = items(l).find((i) => i.ask.source === "Email" && i.ask.author === "Sam Ortiz" && /maximum cover amounts/.test(i.ask.quote));
    check(
      cover && cover.state === "open" && cover.flags.includes("partial") && /minimum cover amount is 5,000/i.test(cover.answer?.quote ?? "") && /maxim/i.test(cover.answer?.left ?? ""),
      `section 10 [model: partial]: a reply that answers part of a question leaves it open, shows the partial answer, and names the part still open (${JSON.stringify(cover && { state: cover.state, flags: cover.flags, a: cover.answer?.quote, left: cover.answer?.left })})`,
    );
    await L.click("view-questions");
    check(await L.exists(`q-left-${cover.id}`), "section 10: the item shows the part that is still open");
    await snap(L, `q-${cover.id}`, "partial-answer.png");
    await snap(L, `q-${ex.id}`, "answer-in-second-screenshot.png");

    // Row 5: a ticket closed while the design has not changed; both links; on the region and the branch.
    const issue1 = lin.get(eng1);
    let t1 = tickets(l).filter((i) => i.ask.url === issue1.url);
    check(
      t1.length === 1 && t1[0].state === "open" && t1[0].flags.includes("mismatch") && t1[0].regionId === quoteRegion && t1[0].ask.source === "Linear" && t1[0].frameUrl === frameUrl("1:10") && t1[0].ask.quote.includes(eng1) && t1[0].scope.includes(quote) &&
        !tickets(l).some((i) => i.ask.url === lin.get(eng2).url),
      `row 5 (plain code): a Linear ticket closed while its Figma frame has not changed is flagged on the region and the branch, with both links; an open ticket whose design has not changed is not (${JSON.stringify(tickets(l).map((i) => ({ q: i.ask.quote, r: i.regionId, f: i.frameUrl })))})`,
    );
    const tk1 = t1[0].id;
    check((await L.exists(`q-ticket-link-${tk1}`)) && (await L.exists(`q-frame-link-${tk1}`)), "row 5: the item has the ticket's link and the frame's link");
    await snap(L, `q-${tk1}`, "ticket-done-design-old.png");
    await L.click("view-screens");
    await L.click(`screen-frame-${figMapId}-1:10`);
    await L.until((x) => x.screens.frame === `${figMapId}/1:10`, 10000, "frame 1:10");
    check((await L.exists(`region-ticket-${quoteRegion}`)) && (await L.exists(`pin-${tk1}`)), "row 5: the region shows the mismatch and its pin");
    await snap(L, null, "ticket-on-region.png");
    await select(L, quote);
    check((await L.exists(`panel-ticket-${tk1}`)) && (await L.exists(`panel-ticket-link-${tk1}`)) && (await L.exists(`panel-frame-link-${tk1}`)), "row 5: the branch panel shows the mismatch with both links");

    // Row 7: who raised and who owns each open item.
    const ola = items(l).filter((i) => (i.state === "open" || i.state === "possibly") && i.regionId === underRegion);
    check(ola.length > 0 && ola.every((i) => i.owner === "Ola" && i.raisedBy === i.ask.author), `row 7: open items on Ola's branch show who raised them and that Ola owns them (${JSON.stringify(ola.map((i) => [i.raisedBy, i.owner]))})`);
    await M.click("view-questions");
    check((await M.exists(`q-raised-${ola[0].id}`)) && (await M.exists(`q-owner-name-${ola[0].id}`)), "row 7: the lead sees who raised it and who owns it");

    console.log("scenario 20: Ola leaves the board");
    await O.click("leave-board");
    await O.until((x) => x.screen === "pick", 15000, "Ola is back at the board list");
    let m = await M.until((x) => x.questions.leftMembers?.includes("Ola") && ola.every((o) => item(x, o.id)?.ownerLeft === "Ola"), 15000, "Ola's items went to the lead");
    check(
      ola.every((o) => item(m, o.id).owner === "Max" && item(m, o.id).ownerLeft === "Ola") && !m.people.some((p) => p.name === "Ola"),
      `row 7: when a member leaves, their open items go to the lead, marked with who left, and they leave the People list (${JSON.stringify(ola.map((o) => [item(m, o.id).owner, item(m, o.id).ownerLeft]))})`,
    );
    check((await M.exists(`q-owner-left-${ola[0].id}`)) && (await M.exists("q-lead")), "row 7: the lead sees which items need a new owner");
    await snap(M, `q-${ola[0].id}`, "owner-left.png");
    await M.click(`q-owner-${ola[0].id}`);
    check(!(await M.exists(`q-owner-${ola[0].id}-${ids.Ola}`)), "row 7: a member who left is not offered as an owner");
    await M.click(`q-owner-${ola[0].id}-${ids.Lea}`);
    l = await L.until((x) => item(x, ola[0].id)?.owner === "Lea" && item(x, ola[0].id)?.ownerLeft === null, 10000, "reassigned");
    check(true, "row 7: the lead reassigns it; the item shows its new owner");

    console.log("scenario 20: the design changes; the ticket check runs again");
    const jobs1 = l.questions.jobsStarted;
    fig.bumpVisualOnly("1:10");
    fig.bumpVisualOnly("1:11");
    await L.click("view-context");
    const r0 = figMap(await L.state()).refreshedAt;
    await L.click(`map-refresh-${figMapId}`);
    l = await L.until((x) => figMap(x).refreshedAt !== r0 && !x.contextMaps.busy[figMapId], 6 * 60000, "map refreshed");
    l = await checkSources(L, 2);
    check(!l.questions.error && l.questions.jobsStarted === jobs1, `row 5: checking Linear again needs no helper thread (${l.questions.error})`);
    const settled = item(l, tk1);
    const t2 = tickets(l).filter((i) => i.ask.url === lin.get(eng2).url);
    check(
      settled.state === "superseded" && t2.length === 1 && t2[0].state === "open" && t2[0].flags.includes("mismatch") && t2[0].regionId === underRegion && t2[0].frameUrl === frameUrl("1:11"),
      `row 5 (the reverse): once the design changes, the closed ticket's flag is settled, and a ticket still open while its design changed is flagged (${JSON.stringify(tickets(l).map((i) => [i.ask.quote, i.state]))})`,
    );
    await L.click("view-questions");
    await snap(L, `q-${t2[0].id}`, "design-changed-ticket-open.png");

    console.log("scenario 20: every helper thread is archived");
    const all = [...l.questions.jobThreads, ...l.contextMaps.jobThreads];
    const provedArchived = async () => {
      for (const id of all) {
        const t = (await mcp(lToken(), "t3_thread_read", { threadId: id, limit: 1 }))?.result?.structuredContent?.thread;
        if (!t || t.archived !== true) return `${id}: ${JSON.stringify(t && { archived: t.archived })}`;
      }
      return null;
    };
    const archivedErr = await waitFor(async () => ((await provedArchived()) === null ? "ok" : null), 30000, "helper threads archived").catch(async () => provedArchived());
    check(archivedErr === "ok", `scenario 20: all ${all.length} helper threads are archived (${archivedErr})`);
  }

  // ---- Scenario 21 (Stored mode flag): on a room with STORED_MODE_ENABLED off, the create screen and the "Turn on sharing"
  // picker list no Stored option and Direct is preselected; on a room with it on, Stored is listed and Direct is still the default. ----
  if (runs(21)) {
    console.log("scenario 21: Stored mode flag off and on");
    const flagShots = process.env.FLAG_SHOTS_DIR;
    const flagPort = await freePort();
    const flagUrl = `http://127.0.0.1:${flagPort}`;
    // The self-host config has the flag off; no --var turns it on here.
    const flagWrangler = spawn(
      path.join(ROOT, "node_modules/.bin/wrangler"),
      ["dev", "--config", path.join(ROOT, "service/wrangler.selfhost.jsonc"), "--ip", "127.0.0.1", "--port", String(flagPort), "--persist-to", path.join(tmp, "room-flag"), "--show-interactive-dev-session=false"],
      { cwd: ROOT, detached: true, stdio: "ignore", env: { ...process.env, CI: "1", WRANGLER_SEND_METRICS: "false" } },
    );
    try {
      await waitFor(() => fetch(`${flagUrl}/health`).then((r) => r.ok, () => false), 60000, "flag-off room /health");
      const dataOff = path.join(tmp, "p21-off");
      const dataOn = path.join(tmp, "p21-on");
      extraDirs.push(dataOff, dataOn);
      const OFF = new App("F21off", dataOff, { COLLABCORE_ROOM_URL: flagUrl, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
      const ON = new App("F21on", dataOn, { COLLABCORE_ROOM_URL: roomUrl, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
      apps.push(OFF, ON);
      OFF.start();
      ON.start();

      await OFF.until((s) => s.screen === "name", 20000, "OFF first run");
      await OFF.type("in-name", "Fay");
      await OFF.click("continue");
      let off = await OFF.until((s) => s.screen === "pick" && s.serviceConfig, 10000, "OFF pick screen with the room's config");
      check(off.serviceConfig.storedModeEnabled === false, "flag off: the room's config says storedModeEnabled false");
      check(
        off.createSharingMode === "direct" && (await OFF.exists("sharing-opt-direct")) && (await OFF.exists("sharing-opt-none")) && !(await OFF.exists("sharing-opt-stored")),
        "flag off: the create screen lists Not shared and Direct, no Stored, and Direct is preselected",
      );
      await OFF.snapTo(flagShots, "1-create-flag-off.png", true);

      await OFF.type("in-board", "Flag off board");
      await OFF.click("sharing-opt-none");
      await OFF.click("create-board");
      await OFF.until((s) => s.screen === "board" && s.live && s.sharingMode === "none", 20000, "OFF not-shared board open");
      await OFF.click("view-context");
      await OFF.click("board-sharing-enable");
      off = await OFF.until((s) => s.boardSharingPicker === "direct", 5000, "OFF turn-on picker open");
      check(
        (await OFF.exists("board-sharing-opt-direct")) && !(await OFF.exists("board-sharing-opt-stored")),
        "flag off: the Turn on sharing picker lists Direct and no Stored, with Direct preselected",
      );
      await OFF.snapTo(flagShots, "2-turn-on-flag-off.png", true);

      await ON.until((s) => s.screen === "name", 20000, "ON first run");
      await ON.type("in-name", "Gus");
      await ON.click("continue");
      const on = await ON.until((s) => s.screen === "pick" && s.serviceConfig, 10000, "ON pick screen with the room's config");
      check(
        on.serviceConfig.storedModeEnabled === true && on.createSharingMode === "direct" && (await ON.exists("sharing-opt-stored")),
        "flag on: the create screen lists Stored, and Direct is still preselected",
      );
      await ON.snapTo(flagShots, "3-create-flag-on.png", true);
    } finally {
      try { process.kill(-flagWrangler.pid, "SIGTERM"); } catch {}
    }
  }

  // ---- Scenario 22 (Paste a link on the map): CollabCore tells the source from the link and reads it the first way that
  // works, with no question: the app's own Notion connection; one plain GET for a public page (no model); the agent's
  // connector (climbing the model ladder only when the reply read nothing); then Claude in Chrome (a stand-in `claude`
  // here, never the real Chrome). A Figma design goes to the screen map. ----
  if (runs(22)) {
    console.log("scenario 22: paste a link on the map");
    const shots22 = process.env.PASTE_SHOTS_DIR;
    const notion22 = await startFakeMcpServer({ mode: "notion" });
    const effort = { id: "effort", values: ["low", "medium", "high", "xhigh"] };
    const t322 = await startFakeT3Server({
      models: [
        { id: "claude-haiku-5-5", label: "Claude Haiku 5.5", options: [effort] },
        { id: "claude-sonnet-5-5", label: "Claude Sonnet 5.5", options: [effort] },
        { id: "claude-sonnet-5-6", label: "Claude Sonnet 5.6", options: [effort] },
      ],
    });
    const connectorRan = [{ type: "dynamic_tool", status: "completed", text: JSON.stringify({ toolName: "mcp__google_drive__read_file" }) }];
    // The helper's reply depends on the link and the model: no Notion and no Figma connector in this agent; the Drive
    // "ladder" file reads nothing on the small model and reads on the medium one; the Drive "auth" file needs a sign-in.
    t322.control.agent = ({ message, modelSelection }) => {
      const small = modelSelection.model.includes("haiku");
      if (message.includes("notion.so")) return { output: { status: "no_connector", connectorName: "Notion" } };
      if (message.includes("figma.com")) return { output: { status: "no_connector", connectorName: "Figma" } };
      if (message.includes("/d/LADDER")) {
        return small
          ? { output: { status: "ok", title: "Ladder file", text: "" }, activity: connectorRan }
          : { output: { status: "ok", title: "Ladder file", docKind: "doc", text: "DRIVE_LADDER_TEXT the quote screen has three states.", connectorName: "Google Drive" }, activity: connectorRan };
      }
      if (message.includes("/d/AUTH")) return { output: { status: "auth_required", connectorName: "Google Drive", reason: "Sign in to Google Drive" } };
      return { output: { status: "error", reason: "unexpected link" } };
    };
    const launches = () => t322.control.calls.filter((c) => c.name === "t3_thread_launch");
    const guideText = "The team guide explains how quotes move from draft to sent. ".repeat(14) + "PUBLIC_PAGE_TEXT_UNIQUE";
    const pages22 = http.createServer((req, res) => {
      if (req.url === "/guide") {
        res.writeHead(200, { "Content-Type": "text/html; charset=utf-8" });
        return res.end(`<html><head><title>Team guide</title><script>var SCRIPT_SHOULD_NOT_APPEAR=1</script></head><body><h1>Team guide</h1><p>${guideText}</p></body></html>`);
      }
      res.writeHead(401, { "Content-Type": "text/html" });
      res.end("<html><body>Sign in</body></html>");
    });
    await new Promise((r) => pages22.listen(0, "127.0.0.1", r));
    const pagesOrigin = `http://127.0.0.1:${pages22.address().port}`;
    // The stand-in `claude` records its arguments and prints the stream-json that Claude in Chrome gives.
    const chromeLog = path.join(tmp, "p22-claude.log");
    const signedIn = path.join(tmp, "p22-signed-in");
    const fakeClaude = path.join(tmp, "p22-claude");
    writeFileSync(
      fakeClaude,
      `#!${process.execPath}
const fs = require("fs");
const url = process.env.COLLABCORE_PAGE;
fs.appendFileSync(${JSON.stringify(chromeLog)}, JSON.stringify({ url, args: process.argv.slice(2) }) + "\\n");
const say = (v) => process.stdout.write(JSON.stringify(v) + "\\n");
let n = 0;
const tool = (name, input, content, is_error = false) => {
  const id = "t" + ++n;
  say({ type: "assistant", message: { content: [{ type: "tool_use", id, name: "mcp__claude-in-chrome__" + name, input }] } });
  say({ type: "user", message: { content: [{ type: "tool_result", tool_use_id: id, content, is_error }] } });
};
const text = (t) => [{ type: "text", text: t }];
const page = (title, at, body) => tool("get_page_text", { tabId: 7 }, text("Title: " + title + "\\nURL: " + at + "\\nSource element: <main>\\n---\\n" + body));
if (url.includes("no-extension")) { say({ type: "result", result: "Browser extension is not connected." }); process.exit(0); }
tool("tabs_context_mcp", { createIfEmpty: true }, text(JSON.stringify({ availableTabs: [{ tabId: 7 }] })));
setTimeout(() => {
  tool("navigate", { tabId: 7, url }, text("Navigated"));
  if (url.includes("figma.com")) tool("computer", { tabId: 7, action: "screenshot" }, [{ type: "image", source: { type: "base64", media_type: "image/png", data: ${JSON.stringify(makePng(400, 240, "design").toString("base64"))} } }]);
  if (url.includes("members") && !fs.existsSync(${JSON.stringify(signedIn)})) page("Sign in", "https://accounts.example.com/login", "Sign in with your password");
  else page(url.includes("figma.com") ? "Quote screens – Figma" : "Private design doc", url, "CHROME_PAGE_TEXT_UNIQUE signed-in content of the page");
  tool("tabs_close_mcp", { tabId: 7 }, text("Closed"));
  say({ type: "result", result: "done" });
}, url.includes("slow") ? 15000 : 1500);
`,
      { mode: 0o755 },
    );
    const chromeRuns = () => (existsSync(chromeLog) ? readFileSync(chromeLog, "utf8").trim().split("\n").map((l) => JSON.parse(l)) : []);
    const data22 = path.join(tmp, "p22");
    extraDirs.push(data22);
    mkdirSync(data22, { recursive: true });
    writeFileSync(path.join(data22, "auth.json"), JSON.stringify({ tokens: { access_token: "fake-t3-token", scope: "orchestration:read orchestration:operate" } }));
    const P = new App("P22", data22, {
      COLLABCORE_ROOM_URL: roomUrl,
      T3_ORIGIN: t322.origin,
      COLLABCORE_MCP_NOTION_URL: notion22.url,
      COLLABCORE_TEST_FETCH_ORIGIN: pagesOrigin,
      COLLABCORE_CLAUDE: fakeClaude,
    });
    apps.push(P);
    P.start();
    const ctxBy = (s, url) => s.contexts.find((c) => c.url === url);
    let pasted = null;
    // Settled: the step is not running, and a filed link is back from the room.
    const settle = (what, ms = 30000) =>
      P.until((s) => s.paste && s.paste.url === pasted && s.paste.step !== "reading" && s.paste.step !== "connecting" && (!s.paste.line.startsWith("Added to the project") || ctxBy(s, pasted)), ms, what);
    const paste = async (url) => {
      pasted = url;
      await P.type("paste-url", url);
      await P.click("paste-add");
      await P.until((x) => x.paste?.url === url, 5000, `paste of ${url} started`);
    };
    try {
      await P.until((s) => s.screen === "name", 20000, "P first run");
      await P.type("in-name", "Pia");
      await P.click("continue");
      await P.until((s) => s.screen === "pick", 10000, "P pick");
      await P.type("in-board", "Paste board");
      await P.click("sharing-opt-none");
      await P.click("create-board");
      await P.until((s) => s.screen === "board" && s.live && s.t3 === "connected" && s.models === 3, 30000, "P board open, stand-in T3 Code connected with three models");
      await P.click("view-map");
      check(await P.exists("paste-url"), "paste: the map has a paste bar");
      await P.snapTo(shots22, "1-map-paste-bar.png", true);

      // Agent skill: offered once T3 Code connects; the test's agent home is a temp folder, never the real ~.
      const home22 = path.join(data22, "agent-home");
      let p = await P.until((s) => s.skill?.offer === "add", 5000, "skill offer");
      check((await P.exists("skill-banner")) && (await P.exists("skill-add")) && (await P.exists("skill-not-now")), "skill: after T3 Code connects the map offers to add the agent skill");
      await P.snapTo(shots22, "0-skill-banner.png", true);
      await P.click("board-project-change");
      await P.click(`board-project-opt-${p.projects.indexOf("No project")}`);
      await P.until((s) => s.boardProject === "No project", 10000, "P: board project set");
      await P.click("skill-add");
      p = await P.until((s) => s.skill?.offer === null && s.skill.files.every((f) => f === "Current"), 5000, "skill written");
      const skillFiles = [".claude/skills/collabcore/SKILL.md", ".agents/skills/collabcore/SKILL.md"].map((f) => path.join(home22, f));
      const skillText = skillFiles.map((f) => (existsSync(f) ? readFileSync(f, "utf8") : ""));
      check(
        skillText.every((t) => t.startsWith("---\nname: collabcore\n") && /<!-- collabcore-version: \S+ · sha256: [0-9a-f]{16} -->/.test(t)) && !(await P.cmd("bounds skill-banner")).ok,
        "skill: Add skill writes SKILL.md for Claude Code and Codex in the agent home, with a version and hash line",
      );
      await waitFor(async () => t322.control.calls.some((c) => c.name === "t3_mcp_server_update" && c.arguments.name === "collabcore" && c.arguments.server?.url), 10000, "pull server registered");
      check(true, "skill: Add skill also registers the board's collabcore MCP server for the project");
      // An edited skill is never overwritten.
      writeFileSync(skillFiles[0], skillText[0].replace("# CollabCore board", "# My board notes"));
      p = await P.until((s) => s.skill?.files[0] === "Edited", 5000, "edited skill seen");
      check(p.skill.offer === null, "skill: a skill the person edited is left alone and not offered again");

      const localText = (item) => readFileSync(path.join(data22, "context-cache", `${item.id}.md`), "utf8");
      const copiesOf = (s, url) => s.contexts.filter((c) => c.url === url).length;

      // Notion, not connected: the agent has no Notion connector, so Chrome reads it at once, with no question.
      const NOTION_A = "https://www.notion.so/Auth-rollout-fedcba9876543210fedcba9876543210";
      await paste(NOTION_A);
      await P.until((s) => s.paste?.line === "Reading in your Chrome with Claude…", 20000, "progress names the app that reads");
      await P.snapTo(shots22, "2-reading-chrome.png", true);
      p = await settle("Notion paste settles");
      const a0 = ctxBy(p, NOTION_A);
      check(
        p.paste.step === "done" && p.paste.line === "Added to the project. Read from your Chrome with Claude." && a0?.via === "browser" && localText(a0).includes("CHROME_PAGE_TEXT_UNIQUE") && p.paste.offer === "Notion",
        `paste: with no Notion connector the page is read from Chrome with no question, and Notion is offered quietly ("${p.paste.line}", offer ${p.paste.offer})`,
      );
      check(launches().length === 1, `paste: the agent was asked once, and a no-connector reply did not climb the ladder (${launches().length} launches)`);
      const run1 = chromeRuns()[0].args;
      const opt = (k) => run1[run1.indexOf(k) + 1];
      check(
        chromeRuns().length === 1 && opt("--model") === "claude-haiku-5-5" && opt("--effort") === "xhigh" && opt("--tools") === "" &&
          opt("--allowedTools") === ["tabs_context_mcp", "navigate", "get_page_text", "tabs_close_mcp"].map((t) => `mcp__claude-in-chrome__${t}`).join(","),
        "chrome: Claude runs on Haiku at xhigh and may only list its tabs, open the page, read it and close the tab",
      );
      await P.snapTo(shots22, "3-done-chrome-offer.png", true);
      await P.click("paste-connect");
      await P.until((s) => s.sourceConnect?.stage === "signing-in" && s.webview?.current?.startsWith(`${notion22.origin}/authorize`), 20000, "Notion sign-in page");
      await P.webClick("Approve access", false, "source-connect-view");
      // A web view click now and then lands before the page settles; one more click if the sign-in is still open.
      if (!(await P.until((s) => !s.sourceConnect, 8000, "sign-in closed").catch(() => false))) {
        console.log("  note: the approve click did not land; clicking again");
        await P.webClick("Approve access", false, "source-connect-view");
      }
      p = await P.until((s) => s.paste?.step === "done" && ctxBy(s, NOTION_A)?.via === "mcp", 30000, "Notion read after connecting");
      check(p.paste.line === "Updated. Read with Notion." && copiesOf(p, NOTION_A) === 1 && ctxBy(p, NOTION_A).id === a0.id && localText(a0).includes("UNIQUE_PASTE_BODY_V1"), `paste: after Connect the same item is read again with the app's Notion connection ("${p.paste.line}")`);

      // Notion, connected: one step, no agent, no Chrome.
      const NOTION_B = "https://www.notion.so/Checkout-spec-0123456789abcdef0123456789abcdef";
      const before = launches().length;
      await paste(NOTION_B);
      p = await settle("connected Notion paste");
      check(p.paste.line === "Added to the project. Read with Notion." && ctxBy(p, NOTION_B)?.via === "mcp" && launches().length === before && chromeRuns().length === 1, `paste: with Notion connected the link is read through MCP in one step ("${p.paste.line}")`);

      // Drive through the agent: the small model reads nothing, so the newest medium model reads it.
      const LADDER = "https://docs.google.com/document/d/LADDER/edit";
      await paste(LADDER);
      p = await settle("Drive ladder paste", 60000);
      const runs22 = launches().slice(before);
      check(
        runs22.length === 2 &&
          runs22[0].arguments.modelSelection.model === "claude-haiku-5-5" && runs22[0].arguments.modelSelection.options?.effort === "xhigh" &&
          runs22[1].arguments.modelSelection.model === "claude-sonnet-5-6" && runs22[1].arguments.modelSelection.options?.effort === "medium",
        `ladder: an empty reply from Haiku at its top effort (xhigh) climbs to the newest Sonnet at medium (${runs22.map((r) => `${r.arguments.modelSelection.model}/${r.arguments.modelSelection.options?.effort}`).join(", ")})`,
      );
      check(p.paste.line === "Added to the project. Read with Sonnet 5.6 (retry)." && localText(ctxBy(p, LADDER)).includes("DRIVE_LADDER_TEXT"), `ladder: the status line says which model read it ("${p.paste.line}")`);

      // A connector that needs a sign-in in the agent: no climb, Chrome reads it. The next Drive link skips the agent.
      const AUTH = "https://docs.google.com/document/d/AUTH/edit";
      const beforeAuth = launches().length;
      await paste(AUTH);
      p = await settle("Drive auth paste");
      check(launches().length === beforeAuth + 1 && ctxBy(p, AUTH)?.via === "browser", `paste: an auth_required reply does not climb (${launches().length - beforeAuth} run) and Chrome reads the page`);
      await paste("https://docs.google.com/document/d/THIRD/edit");
      p = await settle("third Drive paste");
      check(launches().length === beforeAuth + 1 && p.paste.step === "done", "paste: once the agent's connector is known not to work, the next link goes straight to Chrome");

      // A Figma design goes to the screen map. With no connector it is one picture from Chrome, and the same file again stays one map.
      const DESIGN = "https://www.figma.com/design/FILEKEY1/Quote-screens";
      const figmaMaps = (s) => s.contextMaps.maps.filter((m) => m.source === "Figma" || m.source === "figma");
      await paste(DESIGN);
      p = await P.until((s) => s.paste?.url === DESIGN && s.paste.step !== "reading" && figmaMaps(s).length === 1, 30000, "Figma design on the map");
      const frame = figmaMaps(p)[0].items[0];
      check(p.paste.line === "Added a picture of the design to the screen map." && figmaMaps(p)[0].items.length === 1 && frame.title === "Quote screens" && !ctxBy(p, DESIGN), `figma: a design link with no connector becomes a screen on the map, not a source ("${p.paste.line}")`);
      check(chromeRuns().at(-1).args[run1.indexOf("--allowedTools") + 1].endsWith("mcp__claude-in-chrome__computer"), "figma: only a design read may take a screenshot");
      await paste(`${DESIGN}?t=2`);
      p = await settle("same design again");
      check(p.paste.step === "done" && figmaMaps(p).length === 1 && figmaMaps(p)[0].items.length === 1, "figma: the same file pasted again refreshes its map");
      await P.snapTo(shots22, "4-figma-design.png", true);

      // A public page: one GET, no model. Pasted with Cmd+V on the map. Pasted twice: the first item is read again.
      const PUBLIC = "https://docs.example.com/guide";
      const beforePublic = [launches().length, chromeRuns().length];
      await P.click("canvas"); // a click on the map ends typing in the paste bar
      pasted = PUBLIC;
      await P.cmd(`clipboard ${PUBLIC}`);
      await P.cmd("key cmd-v");
      p = await settle("public page paste");
      const pub = ctxBy(p, PUBLIC);
      check(
        p.paste.line === "Added to the project. Read as a public page." && pub?.via === "web" && pub.title === "Team guide" && localText(pub).includes("PUBLIC_PAGE_TEXT_UNIQUE") && !localText(pub).includes("SCRIPT_SHOULD_NOT_APPEAR") && launches().length === beforePublic[0] && chromeRuns().length === beforePublic[1],
        `paste: Cmd+V with a public page reads it with one GET, no model and no Chrome ("${p.paste.line}", title "${pub?.title}")`,
      );
      await P.click("paste-dismiss");
      await paste(PUBLIC);
      p = await settle("public page again");
      check(p.paste.line === "Nothing new. Read as a public page." && copiesOf(p, PUBLIC) === 1, `paste: the same link again reads the first item again and adds nothing ("${p.paste.line}")`);

      // A page behind a sign-in: the GET gets 401, Chrome reads it at once.
      const PRIVATE = "https://intranet.example.com/doc";
      await paste(PRIVATE);
      p = await settle("private page paste");
      check(p.paste.line === "Added to the project. Read from your Chrome with Claude." && ctxBy(p, PRIVATE)?.via === "browser" && ctxBy(p, PRIVATE).title === "Private design doc" && p.paste.offer === null, `chrome: a page that needs a sign-in is read from Chrome with no question ("${p.paste.line}")`);

      // Chrome is not signed in to the site: the link is kept, Open in Chrome opens it, Try again fills the same item.
      const MEMBERS = "https://members.example.com/doc";
      await paste(MEMBERS);
      p = await settle("signed-out page");
      check(p.paste.step === "needs-sign-in" && p.paste.line === "Sign in to members.example.com in Chrome, then try again. Kept as a link." && ctxBy(p, MEMBERS)?.via === "link", `chrome: a sign-in page says which site and keeps the link ("${p.paste.line}")`);
      await P.snapTo(shots22, "5-needs-sign-in.png", true);
      await P.click("paste-open-chrome");
      await P.until((s) => s.lastOpenUrl === MEMBERS, 5000, "Open in Chrome opens the page");
      writeFileSync(signedIn, "");
      await P.click("paste-retry");
      p = await P.until((s) => s.paste?.step === "done" && ctxBy(s, MEMBERS)?.via === "browser", 20000, "retry after sign-in");
      check(p.paste.line === "Updated. Read from your Chrome with Claude." && copiesOf(p, MEMBERS) === 1, `chrome: Try again fills the same item ("${p.paste.line}")`);

      // Claude in Chrome is missing: one action opens its store page.
      await paste("https://intranet.example.com/no-extension");
      p = await settle("no extension");
      check(p.paste.step === "add-extension", `chrome: a missing extension says so ("${p.paste.line}")`);
      await P.snapTo(shots22, "6-add-extension.png", true);
      await P.click("paste-open-chrome");
      await P.until((s) => s.lastOpenUrl?.startsWith("https://chromewebstore.google.com/detail/claude/"), 5000, "the store page opens");

      // Cancel: nothing is filed.
      const SLOW = "https://intranet.example.com/slow";
      await paste(SLOW);
      await P.until((s) => s.paste?.line === "Reading in your Chrome with Claude…", 10000, "slow read runs");
      await P.click("paste-dismiss");
      await sleep(16000);
      p = await P.state();
      check(p.paste === null && !ctxBy(p, SLOW), "paste: Cancel stops the read and files nothing");

      // An address on the person's own network is refused.
      await P.type("paste-url", "https://192.168.1.10/admin");
      await P.click("paste-add");
      p = await P.until((s) => s.toast?.includes("own network"), 5000, "private address refused");
      check(p.paste === null && !chromeRuns().some((r) => r.url.includes("192.168")), "paste: a private address is refused and never opened");

      // Sources drawer: every pasted item under its source.
      await P.cmd("click sources-pill");
      p = await P.until((s) => s.sourceGroups?.length >= 3, 5000, "sources drawer");
      const groupOf = (url) => p.sourceGroups.find((g) => g.ids.includes(ctxBy(p, url)?.id))?.group;
      const want = { [NOTION_A]: "Notion", [NOTION_B]: "Notion", [LADDER]: "Google Drive", [PUBLIC]: "Links", [PRIVATE]: "Links" };
      const wrong = Object.entries(want).filter(([u, g]) => groupOf(u) !== g);
      const shown = [];
      for (const g of ["notion", "links"]) shown.push(await P.exists(`sources-group-${g}`));
      check(
        wrong.length === 0 && shown.every(Boolean) && (await P.exists(`sources-item-${ctxBy(p, PUBLIC).id}`)) && (await P.exists("view-context")) && (await P.exists("view-screens")),
        `sources: the drawer groups items by source (${p.sourceGroups.map((g) => `${g.group} ${g.ids.length}`).join(", ")}) and holds Context and Screens`,
      );
      await P.snapTo(shots22, "9-sources-drawer.png", true);
      await P.click("sources-close");

      // New nav: Map and Inbox in the sidebar; the rare actions in the header ⋯ menu.
      check((await P.exists("view-map")) && (await P.exists("view-inbox")) && !(await P.cmd("bounds view-questions")).ok, "nav: the sidebar has Map and Inbox; Questions sits inside Inbox");
      await P.click("view-inbox");
      check((await P.exists("view-for-you")) && (await P.exists("view-questions")) && (await P.exists("view-decisions")), "nav: Inbox has the Needs you, Questions and Decisions tabs");
      await P.snapTo(shots22, "10-inbox.png", true);
      await P.click("view-map");
      await P.cmd("click header-more");
      check((await P.cmd("bounds switch-boards")).ok && (await P.cmd("bounds room-settings-btn")).ok, "nav: Boards and Room are in the header ⋯ menu");
      await P.snapTo(shots22, "11-header-menu.png", true);
      await P.cmd("click canvas");

      // Card panel: one main button, the rest behind ⋯.
      await P.click("new-thread");
      await P.type("in-title", "Nav check");
      await P.click("dlg-add");
      p = await P.until((s) => s.cards?.some((c) => c.title === "Nav check"), 10000, "card made");
      const navCard = P.card(p, "Nav check");
      if (p.selected !== navCard.id) await P.click(`rail-${navCard.id}`);
      await P.until((s) => s.selected === navCard.id, 5000, "card open");
      check((await P.exists("launch")) && !(await P.cmd("bounds drop")).ok && (await P.exists("pick-model")), "card: Launch is the main action; Drop waits behind ⋯; the model is a Change link");
      await P.cmd("click card-more");
      check((await P.cmd("bounds drop")).ok && (await P.cmd("bounds ask-review")).ok && (await P.cmd("bounds new-child")).ok, "card: ⋯ holds New child thread, Ask for a review and Drop");
      await P.snapTo(shots22, "12-card-panel.png", true);
    } finally {
      await notion22.close();
      await t322.close();
      await new Promise((r) => pages22.close(r));
    }
  }

  // ---- Scenario 23 (context flows down and stays fresh): Ava's parent item reaches Ben's child thread, its launch message
  // and his pull server; Ava's app reads its sources again by itself; Ben's copy follows, and says so when it can't. ----
  if (runs(23)) {
    console.log("scenario 23: context flows down and stays fresh");
    const shots23 = process.env.CONTEXT_FLOW_SHOTS_DIR;
    const t323 = await startFakeT3Server({ models: [{ id: "claude-haiku-5-5", label: "Claude Haiku 5.5", options: [] }] });
    t323.control.agent = () => ({});
    let version = 1;
    let hits = 0;
    const page23 = http.createServer((req, res) => {
      hits++;
      res.writeHead(200, { "Content-Type": "text/html; charset=utf-8" });
      res.end(`<html><head><title>Fee rules</title></head><body><p>${"The fee rules tell how a quote gets its price. ".repeat(14)} FEE_RULES_V${version}</p></body></html>`);
    });
    await new Promise((r) => page23.listen(0, "127.0.0.1", r));
    const [dataE, dataF] = [path.join(tmp, "flow-a"), path.join(tmp, "flow-b")];
    extraDirs.push(dataE, dataF);
    mkdirSync(dataE);
    mkdirSync(dataF);
    writeFileSync(path.join(dataF, "auth.json"), JSON.stringify({ tokens: { access_token: "fake-t3-token", scope: "orchestration:read orchestration:operate" } }));
    const envs = { COLLABCORE_ROOM_URL: roomUrl, COLLABCORE_TEST_FETCH_ORIGIN: `http://127.0.0.1:${page23.address().port}`, COLLABCORE_TEST_REREAD_SECS: "3" };
    const newA = () => new App("FlowA", dataE, { ...envs, T3_ORIGIN: `http://127.0.0.1:${deadT3}` });
    const newB = () => new App("FlowB", dataF, { ...envs, T3_ORIGIN: t323.origin });
    let [A, B] = [newA(), newB()];
    apps.push(A, B);
    A.start();
    B.start();
    const URL23 = "https://docs.example.com/fees";
    const item = (s) => s.contexts.find((c) => c.url === URL23);
    const cached = (data, id) => (existsSync(path.join(data, "context-cache", `${id}.md`)) ? readFileSync(path.join(data, "context-cache", `${id}.md`), "utf8") : "");
    const pull = async (data, name, args) => {
      const { port, token } = JSON.parse(readFileSync(path.join(data, "pull-server.json"), "utf8"));
      const res = await fetch(`http://127.0.0.1:${port}/mcp`, { method: "POST", headers: { "Content-Type": "application/json", Authorization: `Bearer ${token}` }, body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/call", params: { name, arguments: args } }) });
      const { result } = await res.json();
      return result.isError ? { error: result.content[0].text } : result.structuredContent;
    };
    try {
      await A.until((s) => s.screen === "name", 20000, "A first run");
      await A.type("in-name", "Ava");
      await A.click("continue");
      await A.until((s) => s.screen === "pick", 5000, "A pick");
      await A.type("in-board", `Flow board ${TAG}`);
      await A.click("sharing-opt-direct");
      await A.click("create-board");
      let a = await A.until((s) => s.screen === "board" && s.live, 20000, "A board open");
      await B.until((s) => s.screen === "name", 20000, "B first run");
      await B.type("in-name", "Ben");
      await B.click("continue");
      await B.until((s) => s.screen === "pick", 5000, "B pick");
      await B.type("in-link", a.shareLink);
      await B.click("join-board");
      await B.until((s) => s.screen === "board" && s.live && s.online.includes("Ava") && s.t3 === "connected", 30000, "B joined");
      await A.until((s) => s.online.includes("Ben"), 15000, "A sees Ben");

      // Ava's parent thread gets a pasted page; Ben starts a child thread under it.
      await A.click("view-map");
      await A.click("new-thread");
      await A.type("in-title", "Pricing");
      await A.type("in-goal", "Price a quote");
      await A.click("dlg-add");
      a = await A.until((s) => s.cards.some((c) => c.title === "Pricing") && s.selected, 10000, "parent thread");
      const parent = A.card(a, "Pricing");
      await A.type("paste-url", URL23);
      await A.click("paste-add");
      a = await A.until((s) => s.paste?.step === "done" && item(s)?.shared, 20000, "page read and shared");
      check(a.paste.line === "Added to Pricing. Read as a public page." && item(a).cardId === parent.id, `flow: a link pasted with a thread open goes to that thread ("${a.paste.line}")`);
      const id = item(a).id;
      await B.click(`rail-${parent.id}`);
      let b = await B.until((s) => s.selected === parent.id, 10000, "B opens the parent");
      await B.click("new-thread");
      await B.type("in-title", "Fee screen");
      await B.type("in-goal", "Build the fee screen");
      await B.click("dlg-add");
      b = await B.until((s) => s.cards.some((c) => c.title === "Fee screen"), 10000, "child thread");
      const child = B.card(b, "Fee screen");
      if (b.selected !== child.id) await B.click(`rail-${child.id}`);
      b = await B.until((s) => s.selected === child.id && item(s)?.freshness === "latest", 20000, "Ben has the newest copy");

      // The parent's item is in the child's launch message and in Ben's pull server.
      await B.click("launch");
      const sent = await waitFor(() => t323.control.calls.find((c) => c.name === "t3_thread_launch")?.arguments.message, 15000, "launch message sent");
      check(sent.includes("FEE_RULES_V1") && sent.includes('[from the thread above, "Pricing"]'), "flow: the child's launch message has the parent's page, and says it comes from the parent");
      check(sent.includes(`call the CollabCore tool list_context with cardId "${child.id}"`), "flow: the launch message tells the agent to ask for the newest context before new work");
      const listed = await pull(dataF, "list_context", { cardId: child.id });
      const got = await pull(dataF, "get_page", { id, cardId: child.id });
      check(listed.items.length === 1 && listed.items[0].id === id && listed.items[0].from.cardId === parent.id && listed.items[0].freshness === "latest" && listed.items[0].addedBy === "Ava", "flow: list_context gives the child its parent's item, with who, where from and how fresh");
      check(got.text.includes("FEE_RULES_V1") && !!(await pull(dataF, "get_page", { id })).error, "flow: get_page gives the text to the thread that may see it, and refuses without a thread");

      // What the child adds is visible to the parent, marked as the child's.
      const note = path.join(tmp, "fee-notes.txt");
      writeFileSync(note, "FEE_NOTES");
      const added = await B.cmd(`add-file ${note}`);
      a = await A.until((s) => s.contexts.find((c) => c.id === added.id)?.freshness === "latest", 20000, "Ava gets Ben's file");
      const up = (await pull(dataE, "list_context", { cardId: parent.id })).items.find((i) => i.id === added.id);
      const upFile = await pull(dataE, "get_page", { id: added.id, cardId: parent.id });
      check(up?.from.kind === "child thread" && up.from.title === "Fee screen" && readFileSync(upFile.path, "utf8") === "FEE_NOTES", "flow: the parent lists what its child added, marked as the child's, and can open the file");

      // Reading the same content again changes nothing.
      const fetchedAt = item(a).fetchedAt;
      const seen = hits;
      await waitFor(() => hits >= seen + 2, 20000, "two more reads");
      await sleep(1000);
      check(item(await A.state()).fetchedAt === fetchedAt && item(await B.state()).fetchedAt === fetchedAt, "flow: a read that finds the same content sends no update");

      // The page changes: Ava's app sees it by itself and Ben's copy follows.
      version = 2;
      const t0 = Date.now();
      b = await B.until((s) => item(s)?.freshness === "latest" && cached(dataF, id).includes("FEE_RULES_V2"), 30000, "Ben follows the change");
      check(b.selectedLaunchPreview.includes("FEE_RULES_V2"), `flow: a changed page reached Ben with no click (${((Date.now() - t0) / 1000).toFixed(1)} s with a 3 s read interval)`);
      await B.snapTo(shots23, "1-child-with-parent-context.png", true);

      // Ben is away, the page changes, Ava leaves: Ben still has the old copy, and it says so.
      await B.stop();
      version = 3;
      await waitFor(() => cached(dataE, id).includes("FEE_RULES_V3"), 20000, "Ava reads version 3");
      await sleep(1000);
      await A.stop();
      B = newB();
      apps.push(B);
      B.start();
      await B.until((s) => s.screen === "board" && s.live && item(s), 25000, "Ben is back");
      await B.click(`rail-${child.id}`);
      b = await B.until((s) => s.selected === child.id && item(s).freshness === "behind", 15000, "Ben's copy is behind");
      const old = await pull(dataF, "get_page", { id, cardId: child.id });
      check(
        b.selectedLaunchPreview.includes("FEE_RULES_V2") && b.selectedLaunchPreview.includes("Ava is offline and has a newer version.") && old.text.includes("FEE_RULES_V2") && old.freshness === "behind" && /newer version/.test(old.note),
        `flow: with Ava offline the old copy still works and never claims to be new ("${old.note}")`,
      );
      await B.snapTo(shots23, "2-owner-offline-behind.png", true);
      A = newA();
      apps.push(A);
      A.start();
      b = await B.until((s) => item(s)?.freshness === "latest" && s.selectedLaunchPreview?.includes("FEE_RULES_V3"), 40000, "Ben catches up");
      check(!b.selectedLaunchPreview.includes("newer version"), "flow: Ava is back and Ben's copy catches up by itself");
      await B.snapTo(shots23, "3-caught-up.png", true);

      // A copy that fails is tried again by itself: Ava's file is not readable at first, then it is, and nobody clicks.
      await A.click(`rail-${parent.id}`);
      await B.stop();
      const late = path.join(tmp, "late.txt");
      writeFileSync(late, "LATE_FILE");
      const lateId = (await A.cmd(`add-file ${late}`)).id;
      a = await A.until((s) => s.contexts.find((c) => c.id === lateId)?.shared, 10000, "late file shared");
      const lateCopy = a.contexts.find((c) => c.id === lateId).localPath;
      renameSync(lateCopy, `${lateCopy}.away`);
      B = newB();
      apps.push(B);
      B.start();
      b = await B.until((s) => s.contexts.find((c) => c.id === lateId)?.fetchError, 40000, "the first copy fails");
      const firstError = b.contexts.find((c) => c.id === lateId).fetchError;
      renameSync(`${lateCopy}.away`, lateCopy);
      const t1 = Date.now();
      b = await B.until((s) => s.contexts.find((c) => c.id === lateId)?.freshness === "latest", 60000, "the copy is tried again");
      check(readFileSync(b.contexts.find((c) => c.id === lateId).localPath, "utf8") === "LATE_FILE", `flow: a failed copy ("${firstError}") is tried again by itself while the owner is online (${((Date.now() - t1) / 1000).toFixed(1)} s later)`);
    } finally {
      await t323.close();
      page23.closeAllConnections();
      await new Promise((r) => page23.close(r));
    }
  }

  // ---- Demo (only with SCENARIOS=demo, never in the full run): one board, a lead (Maya) and a developer (Sam) on two app
  // instances, one screenshot per step of the story into DEMO_SHOTS_DIR. ----
  if (SCENARIOS?.has("demo")) {
    const shots = process.env.DEMO_SHOTS_DIR || path.join(os.tmpdir(), "collabcore-demo-shots");
    demoNotion = await startFakeMcpServer({ mode: "notion-tree" });
    demoFigma = await startFakeMcpServer({ mode: "figma" });
    const tree = demoNotion.control.tree;
    const fig = demoFigma.control.figma;
    // A small tree keeps the map short: the root, the Quotes area, its API page and two topic pages.
    for (const t of ["Policies", "Payments", "Claims", "Identity", "Underwriting", "Quote expiry", "Broker notes", "Referral flow", "Quote PDF layout", "Rate table updates", "Quote API final spec", "Quote API - FINAL spec v2"]) {
      tree.deletePage(tree.idByTitle(t));
    }
    const dataM = path.join(tmp, "demo-maya");
    const dataS = path.join(tmp, "demo-sam");
    extraDirs.push(dataM, dataS);
    const worktreesFile = path.join(tmp, "demo-worktrees.json");
    const prsFile = path.join(tmp, "demo-prs.json");
    writeFileSync(worktreesFile, "{}");
    writeFileSync(prsFile, "{}");
    const testHooks = { COLLABCORE_TEST_WORKTREES: worktreesFile, COLLABCORE_TEST_PRS: prsFile };
    const M = new App("Maya", dataM, { COLLABCORE_ROOM_URL: roomUrl, COLLABCORE_MCP_NOTION_URL: demoNotion.url, COLLABCORE_MCP_FIGMA_URL: demoFigma.url, ...testHooks });
    const S = new App("Sam", dataS, { COLLABCORE_ROOM_URL: roomUrl, ...testHooks });
    apps.push(M, S);
    M.start();
    S.start();
    const cardOf = (x, id) => x.cards.find((c) => c.id === id);
    const notices = (x, id) => cardOf(x, id)?.notices ?? [];
    const mapBy = (x, source) => x.contextMaps.maps.find((mp) => mp.source === source);
    const select = async (app, id) => {
      await app.click(`rail-${id}`);
      await app.until((x) => x.selected === id, 5000, `${id} selected`);
    };
    const snap = async (app, id, file) => {
      await app.cmd("bounds root");
      if (id) await app.reveal(id);
      await app.snapTo(shots, file, true);
    };
    const tokenOf = (dir) => JSON.parse(readFileSync(path.join(dir, "auth.json"), "utf8")).tokens.access_token;
    const threadText = async (dir, threadId) => JSON.stringify((await mcp(tokenOf(dir), "t3_thread_read", { threadId, limit: 50 }))?.result?.structuredContent?.items ?? []);
    const git = (dir, ...args) => execFileSync("git", ["-C", dir, "-c", "user.name=e2e", "-c", "user.email=e2e@example.com", ...args], { encoding: "utf8" });
    const put = (dir, file, text) => {
      mkdirSync(path.dirname(path.join(dir, file)), { recursive: true });
      writeFileSync(path.join(dir, file), text);
    };
    const connectSource = async (app, menu, srv, source) => {
      await app.click("view-context");
      await app.click("board-ctx-add");
      await app.until((x) => x.contextMenu, 5000, "context menu");
      await app.click(menu);
      await app.until((x) => x.sourceConnect?.stage === "signing-in" && x.webview?.current?.startsWith(`${srv.origin}/authorize`), 20000, `${source} sign-in page`);
      await app.webClick("Approve access", false, "source-connect-view");
      const x = await app.until((y) => y.connectedSources?.includes(source) && !y.sourceConnect && !y.contextPicker?.loading, 20000, `${source} connected`);
      if (x.contextPicker) await app.click("ctx-picker-cancel");
      if ((await app.state()).contextForm) await app.click("ctx-form-cancel");
    };
    const buildMap = async (app, url, source, done, what) => {
      await app.click("view-context");
      await app.click("map-add");
      await app.until((x) => x.contextMaps.formOpen, 5000, "map form");
      await app.type("in-map-url", url);
      await app.click("map-build");
      const x = await app.until((y) => (done(y) && Object.keys(y.contextMaps.busy).length === 0) || Object.keys(y.contextMaps.errors).length > 0, 10 * 60000, what);
      check(Object.keys(x.contextMaps.errors).length === 0, `demo: ${what} (${JSON.stringify(x.contextMaps.errors)})`);
      return mapBy(x, source);
    };
    const launchOn = async (app, dir, cardId) => {
      await select(app, cardId);
      check(await app.exists("board-project-fixed"), `demo: ${app.name}'s launch follows the board's T3 Code project`);
      await app.click("pick-model");
      await app.click(`model-opt-${(await app.state()).modelKeys.indexOf(MODEL)}`);
      await app.click("launch");
      const x = await app.until((y) => cardOf(y, cardId)?.threadId, 30000, `${cardId} launched`);
      const threadId = cardOf(x, cardId).threadId;
      extraThreadsToArchive.push({ dataDir: dir, threadId });
      return threadId;
    };

    console.log("demo 1: Maya creates the board");
    await M.until((x) => x.screen === "name", 20000, "first run");
    await M.type("in-name", "Maya");
    await M.click("continue");
    await M.until((x) => x.screen === "pick", 5000, "pick a board");
    await M.type("in-board", "Car quote app");
    await M.click("sharing-opt-stored");
    await M.until((x) => x.createSharingMode === "stored", 5000, "stored sharing picked");
    await M.click("create-board");
    let m = await M.until((x) => x.screen === "board" && x.live && x.sharingMode === "stored", 20000, "board open");
    check(m.cards.length === 0, "demo 1: Maya's new board is empty");
    await snap(M, null, "01-maya-empty-board.png");
    m = await connectT3(M);
    check(m.questions.model === MODEL, `demo: Maya's helper jobs run on ${MODEL} (${m.questions.model})`);
    // The board's own T3 Code project, so no shot shows the owner's project list.
    await M.click("board-project-change");
    await M.click(`board-project-opt-${m.projects.indexOf("No project")}`);
    await M.until((x) => x.boardProject === "No project", 10000, "board project set");

    console.log("demo 2: Maya adds the Notion spec tree and the Figma file");
    await connectSource(M, "ctx-menu-notion", demoNotion, "notion");
    const nMap = await buildMap(M, tree.rootUrl, "Notion", (y) => mapBy(y, "Notion")?.items.length === tree.list().length, "Notion map built");
    await connectSource(M, "ctx-menu-figma", demoFigma, "figma");
    const fMap = await buildMap(M, fig.fileUrl, "Figma", (y) => mapBy(y, "Figma")?.items.length === 4, "Figma frame map built");
    check(nMap.items.length === 5 && fMap.items.length === 4, `demo 2: the context maps hold ${nMap.items.length} Notion pages and ${fMap.items.length} Figma frames`);
    await snap(M, `map-${nMap.id}`, "02-maya-context-notion-map.png");
    await snap(M, `map-${fMap.id}`, "03-maya-context-figma-map.png");
    await M.click("view-screens");
    await M.until((x) => x.screens.frames.length === 4 && x.screens.frames.every((f) => f.hasImage), 30000, "frames with images");
    await snap(M, null, "04-maya-screens-from-figma.png");

    console.log("demo 3: Maya plans the cards");
    const quotesApi = tree.idByTitle("Quotes API");
    const rating = tree.idByTitle("Rating factors");
    const root = await newCard(M, "Car quote app", "Ship the car quote flow");
    await M.click("spec-edit");
    await M.type("in-spec", "Quotes use the Quotes API. Amounts are in cents.");
    await M.click("spec-save");
    await M.until((x) => cardOf(x, root)?.spec?.version === 1, 10000, "spec v1");
    const form = await newCard(M, "Quote form", "Plan the vehicle and driver screens. Reply with a three-line plan only; do not edit files.", { parent: root });
    const service = await newCard(M, "Quote service", "Plan POST /quotes. Reply with a three-line plan only; do not edit files.", { parent: root });
    await newCard(M, "Payment step", "Card entry and payment", { parent: root });
    const pickPage = async (cardId, itemId) => {
      await select(M, cardId);
      if (!(await M.exists(`scope-item-${itemId}`))) await M.click(`scope-pages-${nMap.id}`);
      await M.click(`scope-item-${itemId}`);
      await M.until((x) => cardOf(x, cardId)?.sources.includes(`${nMap.id}/${itemId}`), 10000, "scope saved");
    };
    const addEndpoint = async (cardId, name) => {
      await select(M, cardId);
      await M.type("in-endpoint", name);
      await M.click("endpoint-add");
      await M.until((x) => cardOf(x, cardId)?.endpoints.includes(name), 10000, `${name} on ${cardId}`);
    };
    for (const id of [quotesApi, rating]) await pickPage(form, id);
    await pickPage(service, quotesApi);
    await addEndpoint(form, "POST /quotes");
    await addEndpoint(service, "POST /quotes");
    await select(M, form);
    await snap(M, "scope", "05-maya-card-scope-and-contract.png");
    await M.click("panel-close");
    await M.click("view-map");
    m = await M.until((x) => x.cards.length === 4, 5000, "four cards");
    await snap(M, null, "06-maya-cards-on-map.png");

    console.log("demo 4: Sam joins from the share link");
    await M.click("share-link");
    const link = (await M.state()).clipboard;
    check(!!link, "demo 4: Maya copies the board's share link");
    await snap(M, null, "07-maya-copies-share-link.png");
    await S.until((x) => x.screen === "name", 20000, "first run");
    await S.type("in-name", "Sam");
    await S.click("continue");
    await S.until((x) => x.screen === "pick", 5000, "pick a board");
    await S.type("in-link", link);
    await S.click("join-board");
    let s = await S.until((x) => x.screen === "board" && x.live && x.cards.length === 4, 20000, "Sam joined and sees the four cards");
    const samId = s.me.id;
    m = await M.until((x) => x.online.includes("Sam") && x.boardOwner === "Maya", 10000, "Maya sees Sam online");
    check(JSON.stringify(s.cards.map((c) => c.title).sort()) === JSON.stringify(m.cards.map((c) => c.title).sort()), "demo 4: both machines show the same board");
    await S.click("view-map");
    await snap(S, null, "08-sam-joined-same-board.png");
    await snap(M, null, "09-maya-sees-sam-online.png");
    await select(M, form);
    await M.click("assign-change");
    await M.click(`assign-${samId}`);
    await M.until((x) => cardOf(x, form)?.assignee === "Sam", 10000, "Quote form assigned to Sam");
    s = await S.until((x) => cardOf(x, form)?.assignee === "Sam", 10000, "Sam sees the assignment");
    await snap(M, "assignee-row", "10-maya-assigns-quote-form-to-sam.png");
    s = await connectT3(S);
    await S.click("view-for-you");
    await S.until((x) => x.view === "for-you", 5000, "For you");
    await snap(S, null, "11-sam-for-you-assigned.png");

    console.log("demo 5: Sam starts his card; a real T3 Code thread gets the context");
    // Two PR clones for the collision step; the test build reads card id -> folder in place of a thread's worktree.
    const seed = path.join(tmp, "demo-seed");
    mkdirSync(seed);
    git(seed, "init", "-q", "-b", "main");
    for (const f of ["src/quote.ts", "src/form.tsx", "src/service.ts", "README.md"]) put(seed, f, "base\n");
    git(seed, "add", ".");
    git(seed, "commit", "-q", "-m", "base");
    for (const [name, files] of [["quote-form", ["src/quote.ts", "src/form.tsx"]], ["quote-service", ["src/quote.ts", "src/service.ts"]]]) {
      git(seed, "checkout", "-q", "-b", name, "main");
      for (const f of files) put(seed, f, `${name}\n`);
      git(seed, "add", ".");
      git(seed, "commit", "-q", "-m", name);
    }
    git(seed, "checkout", "-q", "main");
    const bare = path.join(tmp, "demo-host", "github.com", "acme", "car-quote.git");
    mkdirSync(bare, { recursive: true });
    git(bare, "init", "-q", "--bare", "-b", "main");
    git(seed, "push", "-q", bare, "main", "quote-form:refs/pull/12/head", "quote-service:refs/pull/13/head");
    const clone = (name) => {
      const dir = path.join(tmp, name);
      execFileSync("git", ["clone", "-q", bare, dir]);
      return dir;
    };
    writeFileSync(worktreesFile, JSON.stringify({ [form]: clone("demo-form"), [service]: clone("demo-service") }));
    const formThread = await launchOn(S, dataS, form);
    const handed = await waitFor(async () => ((await threadText(dataS, formThread)).includes("Amounts are in cents") ? true : null), 60000, "spec in Sam's thread");
    check(handed, "demo 5: Sam's real T3 Code thread starts with the board's spec");
    s = await S.until((x) => cardOf(x, form)?.specSent === 1, 30000, "spec v1 recorded at launch");
    await sleep(3000);
    await snap(S, null, "12-sam-started-thread-with-context.png");

    console.log("demo 6: Maya sees the progress live");
    m = await M.until((x) => ["Working", "Idle"].includes(cardOf(x, form)?.status), 60000, "Maya sees Sam's card start");
    check(true, `demo 6: Maya sees Sam's card as "${cardOf(m, form).status}" without a reload`);
    const serviceThread = await launchOn(M, dataM, service);
    await M.click("panel-close");
    await M.click("view-lanes");
    await M.until((x) => x.view === "lanes" && cardOf(x, service)?.status !== "Not started", 60000, "lanes with both branches started");
    await snap(M, null, "13-maya-lanes-both-branches-started.png");

    console.log("demo 7: a question answered from an email screenshot");
    const { files: eml } = makeEmlFixtures(path.join(tmp, "demo-eml"));
    for (const f of [eml.answer, eml.png]) check((await M.cmd(`add-email ${f}`)).ok, `demo 7: Maya adds the email ${path.basename(f)}`);
    await M.click("view-questions");
    await M.click("q-check");
    m = await M.until((y) => y.questions.checks === 1 && !y.questions.busy, 20 * 60000, "the source check");
    for (let same = 0, prev = JSON.stringify(m.questions.items), t = Date.now(); same < 4 && Date.now() - t < 30000; ) {
      await sleep(500);
      m = await M.state();
      const cur = JSON.stringify(m.questions.items);
      same = cur === prev && m.questions.items.length > 0 ? same + 1 : 0;
      prev = cur;
    }
    check(!m.questions.error, `demo 7: the check ran without an error (${m.questions.error})`);
    const fromShot = m.questions.items.find((i) => /licence number moves to the payment step/i.test((i.answer?.attachment?.text ?? "").replace(/\s+/g, " ")));
    check(fromShot && fromShot.state !== "open", `demo 7: the licence question is answered by the screenshot in the email (${JSON.stringify(fromShot?.ask?.quote)}, ${fromShot?.state})`);
    await snap(M, null, "14-maya-question-ledger.png");
    await snap(M, `q-${fromShot.id}`, "15-maya-answer-from-email-screenshot.png");

    console.log("demo 8: the spec changes; Sam resends it to his thread");
    await M.click("view-map");
    await select(M, root);
    await M.click("spec-edit");
    await M.type("in-spec", " The licence number is asked at the payment step.");
    await M.click("spec-save");
    m = await M.until((x) => cardOf(x, root)?.spec?.version === 2, 10000, "spec v2");
    check(m.cards.find((c) => c.id === root).spec.text.includes("payment step"), `demo 8: the spec is now v2 ("${cardOf(m, root).spec.text}")`);
    s = await S.until((x) => cardOf(x, form)?.specBehind === 2, 15000, "Sam's card is behind the spec");
    await select(S, form);
    check((await S.exists(`notice-spec-${form}`)) && (await S.exists(`spec-resend-${form}`)), "demo 8: Sam's card shows the spec change with Resend");
    await snap(S, `notice-spec-${form}`, "16-sam-spec-changed-resend.png");
    await S.click(`spec-resend-${form}`);
    s = await S.until((x) => cardOf(x, form)?.specSent === 2 && cardOf(x, form).specBehind === null, 30000, "spec resent");
    const resent = await waitFor(async () => ((await threadText(dataS, formThread)).includes("payment step") ? true : null), 30000, "spec v2 in Sam's thread");
    check(resent, "demo 8: Resend puts spec v2 into Sam's real thread");

    console.log("demo 9: two branches change the same file");
    const pr = (number, title) => ({ host: "github.com", repository: "acme/car-quote", number, url: `https://github.com/acme/car-quote/pull/${number}`, state: "open", title, baseBranch: "main" });
    writeFileSync(prsFile, JSON.stringify({ [formThread]: [pr(12, "Quote form screens")], [serviceThread]: [pr(13, "POST /quotes service")] }));
    s = await S.until((x) => cardOf(x, form)?.collisions.length === 1 && cardOf(x, service)?.collisions.length === 1, 180000, "Sam sees the collision");
    m = await M.until((x) => cardOf(x, form)?.collisions.length === 1 && cardOf(x, service)?.collisions.length === 1, 30000, "Maya sees the collision");
    check(cardOf(s, form).collisions[0].with === "Quote service" && cardOf(s, form).collisions[0].files.includes("src/quote.ts"), `demo 9: Sam's card warns that Quote service also changes src/quote.ts (${JSON.stringify(cardOf(s, form).collisions)})`);
    await select(S, form);
    check((await S.exists("notice-collision-0")) && (await S.exists("collision-0")), "demo 9: Sam sees the warning in his panel and inbox");
    await snap(S, "notice-collision-0", "17-sam-collision-notice.png");
    await M.click("view-lanes");
    m = await M.until((x) => cardOf(x, form)?.status === "In review", 180000, "Sam's branch in review");
    check(true, `demo 9: Maya sees Sam's open PR as "In review" (her own branch: "${cardOf(m, service).status}")`);
    await snap(M, null, "18-maya-lanes-in-review.png");

    console.log("demo 10: must review blocks done until Sam pulls it");
    await S.click("view-map");
    await select(S, form);
    await S.click("proposal-new");
    await S.until((x) => x.proposalForm === form, 5000, "proposal form");
    await S.type("in-proposal-change", "POST /quotes stops taking the licence number");
    await S.type("in-proposal-reason", "The ledger decision: the licence number moves to the payment step");
    let picked = false;
    for (let i = 0; i < 6 && !picked; i++) {
      if (!(await S.exists(`proposal-target-${i}`))) continue;
      await S.click(`proposal-target-${i}`);
      picked = (await S.state()).proposalPick === 'Scoped(Contract, "POST /quotes")';
    }
    check(picked, "demo 10: Sam targets the POST /quotes contract");
    await S.click("proposal-send");
    s = await S.until((x) => (x.proposals ?? []).some((p) => p.from === form && p.state !== "draft"), 10000, "proposal sent");
    const prop = s.proposals.find((p) => p.from === form);
    check(prop.state === "open" && prop.to === root, `demo 10: Sam's proposal is open on the root card (${prop.state} ${prop.check ?? ""})`);
    await M.click("view-map");
    await select(M, root);
    await M.until((x) => (x.proposals ?? []).some((p) => p.id === prop.id && p.state === "open"), 10000, "Maya sees the proposal");
    await M.click(`proposal-approve-${prop.id}`);
    await M.type("in-why", "Matches the decision in the question ledger");
    await snap(M, `proposal-resolve-${prop.id}`, "19-maya-approves-proposal.png");
    await M.click(`proposal-resolve-${prop.id}`);
    m = await M.until((x) => (x.proposals ?? []).find((p) => p.id === prop.id)?.state === "approved", 10000, "approved");
    s = await S.until((x) => cardOf(x, form)?.mustReview, 15000, "Sam's card must review");
    await select(S, form);
    check(await S.exists("done-blocked"), "demo 10: Mark done is blocked while the must-review notice waits");
    await snap(S, "done-blocked", "20-sam-must-review-blocks-done.png");
    for (const n of notices(s, form).filter((x) => x.kind === "must-review")) {
      await S.click(`notice-pull-${n.id}`);
      await S.until((x) => notices(x, form).find((y) => y.id === n.id)?.state === "pulled", 30000, "must review pulled");
    }
    s = await S.until((x) => !cardOf(x, form).mustReview, 10000, "must review cleared");
    check(!(await S.exists("done-blocked")), "demo 10: after the pull, Mark done is open again");
    await S.click("mark-done");
    await S.until((x) => x.finishing === form, 5000, "finish form");
    await S.type("in-summary", "Vehicle and driver screens planned; the licence number moved to the payment step");
    await S.click("done-confirm");
    s = await S.until((x) => cardOf(x, form)?.status === "Done", 10000, "Sam's card done");
    m = await M.until((x) => cardOf(x, form)?.status === "Done", 10000, "Maya sees it done");
    check(true, "demo 10: Sam marks Quote form done; Maya sees it done");
    await snap(S, null, "21-sam-card-done.png");
    await M.click("view-lanes");
    await snap(M, null, "22-maya-lanes-quote-form-done.png");

    console.log("demo: every helper thread is archived");
    const all = [...m.questions.jobThreads, ...m.contextMaps.jobThreads];
    const provedArchived = async () => {
      for (const id of all) {
        const t = (await mcp(tokenOf(dataM), "t3_thread_read", { threadId: id, limit: 1 }))?.result?.structuredContent?.thread;
        if (!t || t.archived !== true) return `${id}: ${JSON.stringify(t ? { archived: t.archived } : null)}`;
      }
      return null;
    };
    const archivedErr = await waitFor(async () => ((await provedArchived()) === null ? "ok" : null), 30000, "helper threads archived").catch(async () => (await provedArchived()) ?? "ok");
    check(archivedErr === "ok", `demo: all ${all.length} helper threads are archived (${archivedErr}); the two card threads are archived at the end`);
  }

  // ---- update: an installed .app finds a newer release, replaces its own bundle on disk and relaunches from it ----
  if (runs("update")) {
    const root = mkdtempSync(path.join(os.tmpdir(), "cc-update-"));
    const shots = process.env.UPDATE_SHOTS_DIR;
    // A bundle around this run's automation binary; only Info.plist carries the version under test.
    const makeBundle = (dir, version) => {
      const app = path.join(dir, "CollabCore.app");
      mkdirSync(path.join(app, "Contents/MacOS"), { recursive: true });
      execFileSync("/bin/cp", [BIN, path.join(app, "Contents/MacOS/CollabCore")]);
      writeFileSync(
        path.join(app, "Contents/Info.plist"),
        `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>CollabCore</string>
<key>CFBundleIdentifier</key><string>dev.collabcore.app.e2e-update</string>
<key>CFBundleExecutable</key><string>CollabCore</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>${version}</string>
<key>CFBundleVersion</key><string>${version}</string>
</dict></plist>
`,
      );
      execFileSync("codesign", ["--force", "--sign", "-", app]);
      return app;
    };
    const plistVersion = (app) => execFileSync("/usr/libexec/PlistBuddy", ["-c", "Print :CFBundleShortVersionString", path.join(app, "Contents/Info.plist")], { encoding: "utf8" }).trim();
    const installed = makeBundle(path.join(root, "Applications"), "0.0.1");
    const exe = path.join(installed, "Contents/MacOS/CollabCore");
    const released = makeBundle(path.join(root, "release"), "9.9.9");
    const zip = path.join(root, "CollabCore-arm64.zip");
    execFileSync("ditto", ["-c", "-k", "--keepParent", released, zip]);
    const agents = [];
    const server = http.createServer((req, res) => {
      agents.push(req.headers["user-agent"]);
      const port = server.address().port;
      if (req.url === "/latest") {
        res.setHeader("content-type", "application/json");
        res.end(JSON.stringify({ tag_name: "v9.9.9", assets: [{ name: "CollabCore-arm64.zip", browser_download_url: `http://127.0.0.1:${port}/CollabCore-arm64.zip` }] }));
      } else if (req.url === "/CollabCore-arm64.zip") {
        res.end(readFileSync(zip));
      } else {
        res.statusCode = 404;
        res.end();
      }
    });
    await new Promise((r) => server.listen(0, "127.0.0.1", r));
    const pidsOf = () => {
      try {
        return execFileSync("pgrep", ["-f", exe], { encoding: "utf8" }).split("\n").filter(Boolean).map(Number);
      } catch {
        return [];
      }
    };
    let fresh = [];
    try {
      const dataU = path.join(tmp, "pupdate");
      mkdirSync(dataU, { recursive: true });
      const U = new App("Upd", dataU, { COLLABCORE_ROOM_URL: roomUrl, T3_ORIGIN: `http://127.0.0.1:${deadT3}`, COLLABCORE_UPDATE_URL: `http://127.0.0.1:${server.address().port}/latest` });
      U.bin = exe;
      apps.push(U);
      U.start();
      check(plistVersion(installed) === "0.0.1", "update: the installed bundle starts at 0.0.1");
      await waitFor(() => U.exists("update-restart"), 30000, "update control shows");
      check(await U.exists("update-line"), "update: the header shows 'Update available (v9.9.9)' and 'Restart to update'");
      check(agents.length > 0 && agents.every((a) => a === "CollabCore-updater"), `update: requests send only the generic User-Agent (${[...new Set(agents)]})`);
      if (shots) await U.snapTo(shots, "update-available.png", true);
      const oldPid = U.proc.pid;
      await U.click("update-restart");
      await Promise.race([U.exited, sleep(60000)]);
      check(U.proc.exitCode !== null || U.proc.signalCode !== null, "update: the old process quits after the swap");
      check(plistVersion(installed) === "9.9.9", "update: the bundle on disk is now 9.9.9");
      check(!readdirSync(path.dirname(installed)).some((f) => f.startsWith(".CollabCore-update-")), "update: the staging folder is cleaned up");
      fresh = await waitFor(() => {
        const p = pidsOf().filter((p) => p !== oldPid);
        return p.length ? p : null;
      }, 20000, "a new process from the updated bundle");
      check(fresh.length === 1, `update: a new CollabCore process runs from the updated bundle (pid ${fresh})`);
    } finally {
      for (const p of [...fresh, ...pidsOf()]) {
        try {
          process.kill(p, "SIGTERM");
        } catch {}
      }
      server.close();
      rmSync(root, { recursive: true, force: true });
    }
  }

  console.log(`\nPASS: ${checks} checks`);
  }
} catch (e) {
  console.error(`\n${e.message}\nlogs in ${tmp}`);
  process.exitCode = 1;
} finally {
  for (const app of apps) await app.stop().catch(() => {});
  if (tcpTap) await tcpTap.close().catch(() => {});
  if (launchedThreadId) {
    const token = JSON.parse(readFileSync(path.join(dataA, "auth.json"), "utf8")).tokens.access_token;
    const r = await mcp(token, "t3_thread_organize", { threadId: launchedThreadId, action: "archive" }).catch((e) => ({ error: e.message }));
    console.log(`archive ${launchedThreadId}: ${r.error ? JSON.stringify(r.error) : r.result?.isError ? "failed" : "ok"}`);
  }
  for (const { dataDir, threadId } of extraThreadsToArchive) {
    try {
      const token = JSON.parse(readFileSync(path.join(dataDir, "auth.json"), "utf8")).tokens.access_token;
      const r = await mcp(token, "t3_thread_organize", { threadId, action: "archive" }).catch((e) => ({ error: e.message }));
      console.log(`archive ${threadId}: ${r.error ? JSON.stringify(r.error) : r.result?.isError ? "failed" : "ok"}`);
    } catch {}
  }
  if (wrangler) process.kill(-wrangler.pid, "SIGTERM");
  if (fakeMcp) await fakeMcp.close().catch(() => {});
  if (treeMcp) await treeMcp.close().catch(() => {});
  if (treeMcp13) await treeMcp13.close().catch(() => {});
  if (figmaMcp15) await figmaMcp15.close().catch(() => {});
  if (figmaMcp16) await figmaMcp16.close().catch(() => {});
  if (treeMcp16) await treeMcp16.close().catch(() => {});
  if (treeMcp19) await treeMcp19.close().catch(() => {});
  if (driveMcp19) await driveMcp19.close().catch(() => {});
  if (fakeT319) await fakeT319.close().catch(() => {});
  if (figmaMcp20) await figmaMcp20.close().catch(() => {});
  if (linearMcp20) await linearMcp20.close().catch(() => {});
  if (demoNotion) await demoNotion.close().catch(() => {});
  if (demoFigma) await demoFigma.close().catch(() => {});
  for (const dir of [dataA, dataB, dataC, ...extraDirs]) try { rmSync(webStore(dir), { recursive: true, force: true }); } catch {}
  if (pairingLinks.length) console.log(`pairing links made by the test (label "CollabCore test"): ${pairingLinks.join(", ")}; plus one made by the app in scenario 1 (label "CollabCore")`);
  if (!process.exitCode && !process.env.KEEP_DATA) rmSync(tmp, { recursive: true, force: true });
}
