// Two members on one board, driven through the real app: A is signed in to the real T3 Code, B is not.
// Starts `wrangler dev` and two production app servers itself, and removes everything it made at the end.
import { expect, test, type Browser, type BrowserContext, type Locator, type Page } from "@playwright/test";
import { spawn, execFileSync, type ChildProcess } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const SHOTS = "/private/tmp/claude-501/-Users-neezar-zaidi-Desktop-100Hours-Monetize/95de7406-d4ac-47a5-b77d-27f38b100f5c/scratchpad/collab";
const BIN = (name: string) => path.join(ROOT, "node_modules/.bin", name);
const TAG = `e2e ${new Date().toISOString().slice(11, 19)}`;
const PARENT = `Attach check ${TAG}`;
const CHILD = `Launch check ${TAG}`;
const CHILD_GOAL = "Reply with the single word OK.";
const MODEL = "claudeAgent/claude-haiku-5-5";

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

function freePort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const s = createServer();
    s.once("error", reject);
    s.listen(0, "127.0.0.1", () => {
      const { port } = s.address() as { port: number };
      s.close(() => resolve(port));
    });
  });
}

type Proc = { child: ChildProcess; logs: string[]; exited: Promise<unknown> };

function start(cmd: string, args: string[], env: Record<string, string>): Proc {
  const child = spawn(cmd, args, { cwd: ROOT, detached: true, stdio: ["ignore", "pipe", "pipe"], env: { ...process.env, ...env } });
  const logs: string[] = [];
  child.stdout!.on("data", (d) => logs.push(String(d)));
  child.stderr!.on("data", (d) => logs.push(String(d)));
  return { child, logs, exited: new Promise((r) => child.once("exit", r)) };
}

async function stop(p: Proc | undefined) {
  if (!p || p.child.exitCode !== null || p.child.signalCode !== null) return;
  const kill = (sig: NodeJS.Signals) => {
    try {
      process.kill(-p.child.pid!, sig);
    } catch {}
  };
  kill("SIGTERM");
  if (await Promise.race([p.exited.then(() => false), sleep(8000).then(() => true)])) {
    kill("SIGKILL");
    await p.exited;
  }
}

async function waitFor(url: string, p: Proc) {
  for (let i = 0; i < 240; i++) {
    if (p.child.exitCode !== null) throw new Error(`exited early\n${p.logs.join("")}`);
    try {
      if ((await fetch(url)).ok) return;
    } catch {}
    await sleep(250);
  }
  throw new Error(`${url} never came up\n${p.logs.join("")}`);
}

// ---- shared fixtures ----
let tmp = "";
let dataA = "";
let dataB = "";
let roomPort = 0;
let portA = 0;
let portB = 0;
let room: Proc;
let serverA: Proc;
let serverB: Proc | undefined;
let ctxA: BrowserContext;
let ctxB: BrowserContext;
let a: Page;
let b: Page;
let launchedThreadId: string | null = null;

function startApp(port: number, data: string, extra: Record<string, string> = {}) {
  return start(BIN("tsx"), ["src/server/index.ts"], {
    NODE_ENV: "production",
    PORT: String(port),
    COLLABCORE_DATA: data,
    COLLABCORE_SERVICE: `http://127.0.0.1:${roomPort}`,
    ...extra,
  });
}

async function newPage(browser: Browser, port: number) {
  const ctx = await browser.newContext({ permissions: ["clipboard-read", "clipboard-write"], baseURL: `http://127.0.0.1:${port}` });
  const page = await ctx.newPage();
  await page.goto("/");
  return { ctx, page };
}

const card = (page: Page, title: string) => page.locator(`[data-testid=card][data-title="${title}"]`);
const status = (c: Locator) => c.getByTestId("card-status");

test.describe.serial("CollabCore: two members, one board", () => {
  test.beforeAll(async ({ browser }) => {
    test.setTimeout(240_000);
    mkdirSync(SHOTS, { recursive: true });
    tmp = mkdtempSync(path.join(tmpdir(), "collabcore-e2e-"));
    dataA = path.join(tmp, "a");
    dataB = path.join(tmp, "b");
    mkdirSync(dataA);
    mkdirSync(dataB);
    // A uses a copy of the developer's T3 Code sign-in. T3 issues no refresh tokens, so the original stays valid.
    copyFileSync(path.join(ROOT, ".data/auth.json"), path.join(dataA, "auth.json"));
    execFileSync(BIN("vite"), ["build"], { cwd: ROOT, stdio: "ignore" });

    [roomPort, portA, portB] = [await freePort(), await freePort(), await freePort()];
    const noT3 = await freePort(); // B's T3 Code lives elsewhere: nothing listens here.
    room = start(
      BIN("wrangler"),
      ["dev", "--config", "service/wrangler.jsonc", "--ip", "127.0.0.1", "--port", String(roomPort), "--persist-to", path.join(tmp, "room"), "--show-interactive-dev-session=false"],
      { WRANGLER_SEND_METRICS: "false", CI: "1" },
    );
    await waitFor(`http://127.0.0.1:${roomPort}/health`, room);
    serverA = startApp(portA, dataA);
    serverB = startApp(portB, dataB, { T3_ORIGIN: `http://127.0.0.1:${noT3}` });
    (serverB as Proc & { noT3?: number }).noT3 = noT3;
    await waitFor(`http://127.0.0.1:${portA}/api/state`, serverA);
    await waitFor(`http://127.0.0.1:${portB}/api/state`, serverB);
    ({ ctx: ctxA, page: a } = await newPage(browser, portA));
    ({ ctx: ctxB, page: b } = await newPage(browser, portB));
  });

  test.afterAll(async () => {
    await ctxA?.close().catch(() => {});
    await ctxB?.close().catch(() => {});
    await stop(serverA);
    await stop(serverB);
    await stop(room);
    if (launchedThreadId) {
      // Archive the one thread this test launched, using the developer's own sign-in.
      const { T3 } = await import("../src/server/t3");
      const t3 = new T3(() => "http://127.0.0.1:3773", "http://127.0.0.1:4317/oauth/callback");
      await t3.connect();
      await t3.call("t3_thread_organize", { threadId: launchedThreadId, action: "archive" }).catch((e: Error) => console.log("archive failed:", e.message));
      console.log("archived test thread", launchedThreadId);
    }
    if (tmp) rmSync(tmp, { recursive: true, force: true });
  });

  test("1. attach: B joins A's board and sees A's attached thread live", async () => {
    // First run on A: name, then create a board.
    await expect(a.getByLabel("Your name")).toBeVisible();
    await a.screenshot({ path: `${SHOTS}/first-run.png` });
    await a.getByLabel("Your name").fill("Ava");
    await a.getByRole("button", { name: "Continue" }).click();
    await a.getByLabel("Board name").fill(`Team board ${TAG}`);
    await a.getByRole("button", { name: "Create a board" }).click();
    await expect(a.getByTestId("board-name")).toHaveText(`Team board ${TAG}`);
    await expect(a.getByTestId("t3-status")).toHaveText("T3 Code connected");

    await a.getByRole("button", { name: "Share link" }).click();
    await expect(a.getByRole("button", { name: "Link copied" })).toBeVisible();
    const link = await a.evaluate(() => navigator.clipboard.readText());
    expect(link).toMatch(new RegExp(`^http://127\\.0\\.0\\.1:${roomPort}/rooms/[A-Za-z0-9_-]+#.+`));

    // B: name, then join with A's link. B has no T3 Code here.
    await b.getByLabel("Your name").fill("Ben");
    await b.getByRole("button", { name: "Continue" }).click();
    await b.getByLabel("Link from a teammate").fill(link);
    await b.getByRole("button", { name: "Join with a link" }).click();
    await expect(b.getByTestId("board-name")).toHaveText(`Team board ${TAG}`);
    await expect(b.getByTestId("t3-status")).toContainText("T3 Code not connected");

    // Both see each other online.
    await expect(a.locator('[data-testid=member][data-online=true]', { hasText: "Ben" })).toHaveCount(1);
    await expect(b.locator('[data-testid=member][data-online=true]', { hasText: "Ava" })).toHaveCount(1);

    // A adds a card and attaches one of A's existing T3 Code threads.
    await a.getByRole("button", { name: "New thread" }).click();
    await a.getByLabel("Title").fill(PARENT);
    await a.getByLabel("Goal").fill("Show teammates what this thread is for");
    await a.getByRole("button", { name: "Add to board" }).click();
    const panelA = a.getByTestId("panel");
    await expect(panelA.getByLabel("Title")).toHaveValue(PARENT);
    await panelA.getByRole("tab", { name: "Attach existing" }).click();
    const firstThread = panelA.locator(".thread-list button").first();
    await expect(firstThread).toBeVisible();
    await firstThread.click();
    await expect(panelA.getByTestId("open-in-t3")).toHaveAttribute("href", /^t3code:\/\/threads\//);
    await expect(status(card(a, PARENT))).not.toHaveText("Not started");

    // B sees it without reloading: A's name, the goal and a status from A's T3 Code.
    const onB = card(b, PARENT);
    await expect(onB).toBeVisible();
    await expect(onB.getByTestId("card-owner")).toHaveText("Ava");
    await expect(onB.locator(".goal")).toHaveText("Show teammates what this thread is for");
    await expect(status(onB)).toHaveText(/^(Working|Idle|Needs someone|In review|Ready to finish)$/);

    // B drags the card; A sees it move.
    await panelA.getByRole("button", { name: "Close" }).click();
    const before = (await card(a, PARENT).boundingBox())!;
    const box = (await onB.boundingBox())!;
    await b.mouse.move(box.x + 60, box.y + 18);
    await b.mouse.down();
    await b.mouse.move(box.x + 160, box.y + 90, { steps: 12 });
    await b.mouse.move(box.x + 260, box.y + 158, { steps: 12 });
    await b.mouse.up();
    await expect.poll(async () => (await card(a, PARENT).boundingBox())!.x - before.x).toBeGreaterThan(80);
    await expect.poll(async () => (await card(a, PARENT).boundingBox())!.y - before.y).toBeGreaterThan(60);
  });

  test("2. launch: A launches a child card; B watches it go from Not started to Working to Idle", async () => {
    await card(a, PARENT).click();
    await a.getByRole("button", { name: "New thread" }).click();
    const dialog = a.getByRole("form", { name: "New thread" });
    await expect(dialog.getByLabel("Part of")).toHaveValue(/.+/); // the selected card is the parent
    await dialog.getByLabel("Title").fill(CHILD);
    await dialog.getByLabel("Goal").fill(CHILD_GOAL);
    await dialog.getByRole("button", { name: "Add to board" }).click();

    const onB = card(b, CHILD);
    await expect(status(onB)).toHaveText("Not started");
    await expect(b.locator(`.react-flow__edge[data-id^="tree-"]`)).toHaveCount(1);

    const panelA = a.getByTestId("panel");
    await expect(panelA.getByLabel("Title")).toHaveValue(CHILD);
    await panelA.getByLabel("Project").selectOption({ label: "No project" });
    await panelA.getByLabel("Model").selectOption(MODEL);
    await panelA.getByRole("button", { name: "Launch in T3 Code" }).click();

    await expect(status(onB)).toHaveText("Working", { timeout: 60_000 });
    const href = await panelA.getByTestId("open-in-t3").getAttribute("href");
    expect(href).toMatch(/^t3code:\/\/threads\/[^/]+\/[^/]+$/);
    launchedThreadId = decodeURIComponent(href!.split("/").pop()!);

    await expect(status(onB)).toHaveText("Idle", { timeout: 180_000 });
    await expect(onB.getByTestId("card-latest")).toHaveText(/\S/, { timeout: 20_000 });
    console.log("latest line on B:", await onB.getByTestId("card-latest").textContent());
    await a.screenshot({ path: `${SHOTS}/a-panel-own.png` });

    // B opens A's card: read-only details, no chat.
    await onB.click();
    const panelB = b.getByTestId("panel");
    await expect(panelB).toContainText("Ava's thread");
    await expect(panelB.getByTestId("panel-goal")).toHaveText(CHILD_GOAL);
    await expect(panelB.getByTestId("panel-latest")).toHaveText(/\S/);
    await expect(panelB.locator("input, textarea, select")).toHaveCount(0);
    await expect(panelB.getByRole("button", { name: "Mark done" })).toHaveCount(0);
    await b.screenshot({ path: `${SHOTS}/b-panel-teammate.png` });
    await panelB.getByRole("button", { name: "Close" }).click();
  });

  test("3. finish: A marks the child done; the board survives a reload and a server restart", async () => {
    const panelA = a.getByTestId("panel");
    await expect(panelA.getByLabel("Title")).toHaveValue(CHILD);
    await panelA.getByRole("button", { name: "Mark done" }).click();
    await expect(status(card(b, CHILD))).toHaveText("Done");
    await expect(panelA.getByRole("button", { name: "Reopen" })).toBeVisible();
    await panelA.getByRole("button", { name: "Close" }).click();

    const titles = async (page: Page) => (await page.locator("[data-testid=card]").evaluateAll((els) => els.map((e) => e.getAttribute("data-title")))).sort();
    const want = [PARENT, CHILD].sort();

    await a.reload();
    await expect(a.locator("[data-testid=card]")).toHaveCount(2);
    expect(await titles(a)).toEqual(want);
    await expect(status(card(a, CHILD))).toHaveText("Done");
    await expect(card(a, PARENT).getByTestId("card-owner")).toHaveText("Ava");
    await a.screenshot({ path: `${SHOTS}/a-board.png` });

    // Restart B's server on the same data folder: B is still on the same board.
    const oldPid = serverB!.child.pid;
    await stop(serverB);
    expect(await fetch(`http://127.0.0.1:${portB}/api/state`).then(() => "up", () => "down")).toBe("down");
    serverB = startApp(portB, dataB, { T3_ORIGIN: `http://127.0.0.1:${(serverB as Proc & { noT3?: number }).noT3}` });
    await waitFor(`http://127.0.0.1:${portB}/api/state`, serverB);
    expect(serverB.child.pid).not.toBe(oldPid);
    await b.reload();
    await expect(b.getByTestId("board-name")).toHaveText(`Team board ${TAG}`);
    await expect(b.locator("[data-testid=card]")).toHaveCount(2);
    expect(await titles(b)).toEqual(want);
    await expect(status(card(b, CHILD))).toHaveText("Done");
    await expect(b.locator('[data-testid=member][data-online=true]', { hasText: "Ava" })).toHaveCount(1);
    await b.screenshot({ path: `${SHOTS}/b-board.png` });

    await b.emulateMedia({ colorScheme: "dark" });
    await card(b, PARENT).click();
    await expect(b.getByTestId("panel")).toBeVisible();
    await b.screenshot({ path: `${SHOTS}/b-board-dark.png` });
  });
});
