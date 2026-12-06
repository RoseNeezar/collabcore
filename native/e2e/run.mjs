// End-to-end check of the native client: two real app processes against a real `wrangler dev` room and the real
// T3 Code on :3773. A starts from an empty data dir and connects the way a person does (the app makes the pairing link itself with
// the `t3` CLI, then T3 Code's approval page inside the app); B has no T3 Code; C has no `t3` command and pastes a link.
// Run: node native/e2e/run.mjs   (builds with --features automation first)
import { spawn, execFileSync } from "node:child_process";
import { copyFileSync, createWriteStream, existsSync, mkdirSync, mkdtempSync, openSync, readdirSync, readFileSync, realpathSync, rmSync, statSync, writeFileSync } from "node:fs";
import { createHash, randomBytes } from "node:crypto";
import dgram from "node:dgram";
import http from "node:http";
import { createConnection, createServer } from "node:net";
import os from "node:os";
import path from "node:path";
import readline from "node:readline";
import { startFakeMcpServer } from "./fake-mcp.mjs";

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
const SLEEP_PAUSE_MS = Number(process.env.SLEEP_PAUSE_MS || 28000);
const OWNER_FIXED_SHOT = process.env.OWNER_FIXED_SHOT;
const LIVE_ROOM_URL = (process.env.LIVE_ROOM_URL || "").trim().replace(/\/+$/, "");
const LIVE_ROOM_TOKEN = (process.env.LIVE_ROOM_TOKEN || "").trim();
const T3_CLI = path.join(os.homedir(), ".t3/bin/t3");
const LINK_EXPIRED = "That link has expired or was already used. Create a new one in T3 Code.";
const NO_AUTO_LINK = "Could not create a link automatically. Paste one from T3 Code.";
const pairingLinks = [];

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
          id.startsWith("ctx-scope-") ||
          id.startsWith("source-connect-")
        ? []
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
  async click(id) {
    const r = await waitFor(async () => {
      await this.reveal(id);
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

function sendRawWsOp(roomPort, roomId, secret, member, op) {
  return new Promise((resolve, reject) => {
    const ws = new WebSocket(`ws://127.0.0.1:${roomPort}/rooms/${roomId}/ws`, {
      headers: { Authorization: `Bearer ${secret}` },
    });
    const timer = setTimeout(() => {
      try { ws.close(); } catch {}
      reject(new Error("raw ws op timed out"));
    }, 10000);
    ws.addEventListener("open", () => {
      ws.send(JSON.stringify({ t: "hello", member, protocolVersion: 2 }));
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
let launchedThreadId = null;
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
    await SB.click(`ctx-get-${storedFileRes.id}`);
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
    await DA.click(`ctx-share-${directFileRes.id}`);
    await DB.until((s) => s.contexts.find((c) => c.id === directFileRes.id)?.shared, 15000, "LiveDB sees direct shared file");

    await DB.click(`rail-${directCard.id}`);
    await DB.until((s) => s.selected === directCard.id, 5000, "LiveDB opened card");
    await DB.click(`ctx-get-${directFileRes.id}`);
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
  wrangler = spawn("npx", ["wrangler", "dev", "--config", "service/wrangler.selfhost.jsonc", "--ip", "127.0.0.1", "--port", String(roomPort), "--persist-to", path.join(tmp, "room"), "--show-interactive-dev-session=false"], {
    cwd: ROOT,
    env: { ...process.env, WRANGLER_SEND_METRICS: "false", CI: "1" },
    stdio: ["ignore", openSync(path.join(tmp, "wrangler.log"), "a"), openSync(path.join(tmp, "wrangler.err.log"), "a")],
    detached: true,
  });
  await waitFor(() => fetch(`${roomUrl}/health`).then((r) => r.ok, () => false), 60000, "room /health");
  console.log(`room: wrangler dev on ${roomPort}, data in ${tmp}`);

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
  check(
    a.view === "for-you" && a.headline === "Nothing needs you right now" && (await A.exists("headline")) && (await A.exists("new-thread-empty")),
    `A: opens on For you ("${a.headline}") with a New thread button on the empty board`,
  );
  check(
    (await A.exists("view-map")) && (await A.exists("view-lanes")) && (await A.exists("view-for-you")) && a.people.length === 1 && a.people[0].name === "Ava" && a.people[0].presence === "you",
    "A: rail has Map, Lanes, For you and lists Ava as you",
  );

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
  await A.click("ctx-add-btn");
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
  await A.click("ctx-picker-scope-board");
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

  // Thread-scoped link (Figma — link-only fallback with plain one-line reason)
  await A.click("ctx-add-btn");
  await A.click("ctx-menu-figma");
  a = await A.until((s) => s.contextForm?.source === "figma", 5000, "A: Figma fallback link form opened");
  check(
    typeof a.contextForm?.fallbackReason === "string" && a.contextForm.fallbackReason.length > 0 && (await A.exists("ctx-fallback-reason")),
    `A: Figma falls back to link form with plain reason ("${a.contextForm?.fallbackReason}")`,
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
  check(a.view === "for-you", "A: opens on For you again after the restart");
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
  await A.click("view-for-you");
  a = await A.until((s) => s.view === "for-you", 5000, "for you view again");
  await A.click(`rail-${parentCard.id}`);
  a = await A.until((s) => s.webview?.requested === page(parentCard) && s.webview.shown && s.webview.current?.startsWith(page(parentCard)), 20000, "parent's T3 Code page shown");
  check(!a.webview.current.includes("/pair") && !(await A.exists("pane-connect")), "A: after a restart the web view is still signed in (no pairing page)");
  const view = (await A.cmd("bounds thread-view")).bounds;
  const win = (await A.cmd("bounds root")).bounds;
  const centre = (await A.cmd("bounds for-you")).bounds;
  check(
    view[2] >= 359 && view[0] >= centre[0] + centre[2] && Math.abs(view[0] + view[2] - win[2]) < 2,
    `A: own attached card shows ${a.webview.requested} (page now at ${a.webview.current}) in a ${view[2]}x${view[3]} view from the end of For you (x ${centre[0] + centre[2]}) to the window edge (${win[2]})`,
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

  await DA.click("ctx-add-btn");
  await DA.click("ctx-menu-notion");
  await DA.until((s) => s.contextPicker?.source === "notion" && !s.contextPicker.loading && s.contextPicker.hits.length >= 2, 15000, "DA picker loaded");
  await DA.click("ctx-picker-scope-board");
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
  check(!directNotion.shared && !directFile.shared, "DA: items are not shared by default");

  // DA shares both items
  await DA.click(`ctx-share-${directNotion.id}`);
  await DA.click(`ctx-share-${directFile.id}`);
  da = await DA.until(
    (s) => s.contexts.find((c) => c.id === directNotion.id)?.shared && s.contexts.find((c) => c.id === directFile.id)?.shared,
    10000,
    "DA shared both items",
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
    const dropB = (await DA.cmd("bounds drop")).bounds;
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
      "DA: owner pane action row (Mark done, Drop) stays pinned and unclipped below shared items",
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
  check((await DB.exists(`ctx-get-${directNotion.id}`)) && (await DB.exists(`ctx-get-${directFile.id}`)), "DB: sees Get action for both shared items");
  await DB.sharingSnap("3-teammate-get-action.png");

  // DB gets both items directly peer-to-peer from DA
  await DB.click(`ctx-get-${directNotion.id}`);
  await DB.click(`ctx-get-${directFile.id}`);
  db = await DB.until(
    (s) =>
      s.contexts.find((c) => c.id === directNotion.id)?.fetchState === "ready" &&
      s.contexts.find((c) => c.id === directFile.id)?.fetchState === "ready",
    20000,
    "DB fetched both items directly from DA",
  );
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

  // Hash mismatch rejection: DA adds another file, shares it, then we publish a mismatched hash and DB rejects it
  const tamperPath = path.join(tmp, "tamper.pdf");
  const tamperBytes = Buffer.from("%PDF-1.4\n% TAMPER_TEST_PAYLOAD\n%%EOF\n");
  writeFileSync(tamperPath, tamperBytes);
  const tamperRes = await DA.cmd(`add-file ${tamperPath}`);
  await DA.until((s) => s.contexts.some((c) => c.id === tamperRes.id), 10000, "tamper file added");
  const { roomId: directRoomId, secret: directSecret } = parseRoomLink(da.shareLink);
  await sendRawWsOp(roomPort, directRoomId, directSecret, da.me, {
    op: "context.share",
    id: tamperRes.id,
    shared: true,
    sharedSize: tamperBytes.length,
    sharedHash: "0".repeat(64),
  });
  await DB.click(`rail-${directCard.id}`);
  await DB.until((s) => s.contexts.find((c) => c.id === tamperRes.id)?.shared, 10000, "DB sees tampered item shared");
  await DB.click(`ctx-get-${tamperRes.id}`);
  db = await DB.until((s) => s.contexts.find((c) => c.id === tamperRes.id)?.fetchError?.includes("discarded"), 15000, "DB rejected hash mismatch");
  const dbTamperCtx = db.contexts.find((c) => c.id === tamperRes.id);
  check(
    dbTamperCtx.fetchState === "available" && !dbTamperCtx.localPath && !existsSync(path.join(dataDB, "context-files", tamperRes.id)),
    `DB: hash mismatch rejected and discarded ("${dbTamperCtx.fetchError}")`,
  );

  // Add a clean shared file before quitting DA so DB's offline screenshot shows only the offline line (no mismatch toast)
  const offlinePath = path.join(tmp, "rollout-notes.pdf");
  writeFileSync(offlinePath, Buffer.from("%PDF-1.4\n% OFFLINE_CHECK\n%%EOF\n"));
  const offlineRes = await DA.cmd(`add-file ${offlinePath}`);
  await DA.until((s) => s.contexts.some((c) => c.id === offlineRes.id), 10000, "offline test file added");
  await DA.click(`ctx-share-${offlineRes.id}`);
  await DB.until((s) => s.contexts.find((c) => c.id === offlineRes.id)?.shared, 10000, "DB sees offline test file shared");

  // Quit DA -> DB sees the exact offline line for un-fetched shared item
  await DA.stop();
  db = await DB.until(
    (s) => !s.online.includes("Ava") && s.contexts.find((c) => c.id === offlineRes.id)?.fetchState === "unavailable",
    15000,
    "DB sees Ava offline",
  );
  const offlineReason = db.contexts.find((c) => c.id === offlineRes.id)?.fetchReason;
  check(
    offlineReason === "Ava is offline. You can get this when they are back." && (await DB.exists(`ctx-unavail-${offlineRes.id}`)),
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
  // Leave default "Not shared" and upgrade once inside the board!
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
  await sendRawWsOp(roomPort, storedRoomId, storedSecret, sa.me, { op: "board.sharing", mode: "direct" });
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

  await SA.click("ctx-add-btn");
  await SA.click("ctx-menu-notion");
  await SA.until((s) => s.contextPicker?.source === "notion" && !s.contextPicker.loading && s.contextPicker.hits.length >= 2, 15000, "SA picker loaded");
  await SA.click("ctx-picker-scope-board");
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
  await sendRawWsOp(roomPort, storedRoomId, storedSecret, sbOld.me, { op: "context.share", id: storedNotion.id, shared: false });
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
  await SB.click(`ctx-get-${storedNotion.id}`);
  await SB.click(`ctx-get-${storedFile.id}`);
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
    await DL1.click(`ctx-share-${dlAdd.id}`);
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
    await DL2.click(`ctx-get-${dlAdd.id}`);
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
    check((await PA.exists("offline-banner")) && (await PA.exists("rail-status")), "B1: offline state shows shape + word banner and rail status");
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
  if (wrangler) process.kill(-wrangler.pid, "SIGTERM");
  if (fakeMcp) await fakeMcp.close().catch(() => {});
  for (const dir of [dataA, dataB, dataC, ...extraDirs]) try { rmSync(webStore(dir), { recursive: true, force: true }); } catch {}
  if (pairingLinks.length) console.log(`pairing links made by the test (label "CollabCore test"): ${pairingLinks.join(", ")}; plus one made by the app in scenario 1 (label "CollabCore")`);
  if (!process.exitCode && !process.env.KEEP_DATA) rmSync(tmp, { recursive: true, force: true });
}
