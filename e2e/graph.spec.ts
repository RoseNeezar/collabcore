// Drives the real app against the real local T3 Code. Needs T3 Code running and Graph T3 already
// connected (approved once). Threads run on Claude Haiku in "No project" to keep them cheap.
import { expect, test, type Locator, type Page } from "@playwright/test";

const TAG = `[e2e ${Date.now()}]`;
const PROJECT = "No project";
const MODEL = "claudeAgent/claude-haiku-5-5";

const card = (page: Page, prefix: string) => page.locator(`[data-testid=graph-node][data-title^="${TAG} ${prefix}"]`);
const status = (c: Locator) => c.getByTestId("node-status");

async function dragFromPortTo(page: Page, from: Locator, to: { x: number; y: number }) {
  const port = await from.locator(".port-out").boundingBox();
  if (!port) throw new Error("no output port");
  await page.mouse.move(port.x + port.width / 2, port.y + port.height / 2);
  await page.mouse.down();
  await page.mouse.move(to.x, to.y, { steps: 15 });
  await page.mouse.up();
}

test.afterAll(async ({ request }) => {
  // Take the test nodes off the graph. Their T3 threads stay in T3 Code's "No project".
  const state = await (await request.get("/api/state")).json();
  for (const n of state.nodes) if (n.title.startsWith("[e2e ")) await request.delete(`/api/nodes/${n.id}`);
});

test("root → drag-branch → drag roll-up → serial build lane", async ({ page }) => {
  await page.goto("/");
  await expect(page.locator(".conn.c-connected"), "Graph T3 must be connected to T3 Code").toBeVisible();

  // 1. New root (keyboard N), discussion, cheap model.
  await page.keyboard.press("n");
  const composer = page.getByRole("dialog", { name: "New root" });
  await composer.getByLabel("Project").selectOption({ label: PROJECT });
  await composer.getByLabel("Model").selectOption(MODEL);
  await composer.locator("textarea").fill(`${TAG} root. In one sentence: why do CLIs need short names?`);
  await composer.locator("textarea").press("Meta+Enter");
  const root = card(page, "root");
  await expect(root).toBeVisible();
  await expect(status(root)).toHaveText(/Done/, { timeout: 120_000 });

  // 2. Drag the root's output port into empty space → branch composer at that spot.
  await page.getByRole("button", { name: "Close details" }).click();
  const rootBox = (await root.boundingBox())!;
  await dragFromPortTo(page, root, { x: rootBox.x - 220, y: rootBox.y + rootBox.height + 160 });
  const branchComposer = page.getByRole("dialog", { name: "Branch" });
  await expect(branchComposer).toContainText("Branch off");
  await branchComposer.locator("textarea").fill(`${TAG} names. List exactly two short CLI names, one per line.`);
  await branchComposer.locator("textarea").press("Meta+Enter");
  const branch = card(page, "names");
  await expect(branch).toBeVisible();
  await expect(page.locator(".react-flow__edge.edge-branch")).not.toHaveCount(0);
  await expect(status(branch)).toHaveText(/Done/, { timeout: 120_000 });
  await expect(branch).toContainText("claude-haiku-5-5"); // inherited the parent's model

  // 3. Drop the branch's output port on the root's input port → roll up.
  await page.getByRole("button", { name: "Close details" }).click();
  const rootIn = (await root.locator(".port-in").boundingBox())!;
  await dragFromPortTo(page, branch, { x: rootIn.x + rootIn.width / 2, y: rootIn.y + rootIn.height / 2 });
  await expect(page.getByRole("status")).toContainText("Rolled");
  await expect(page.locator(".react-flow__edge.edge-rollup")).toHaveCount(1);
  // The root picks the rolled-up result up as a new turn and finishes it.
  await expect(status(root)).toHaveText(/Discussing|Starting/, { timeout: 20_000 });
  await expect(status(root)).toHaveText(/Done/, { timeout: 120_000 });

  // 4. Two builds back to back: the second waits in the build lane.
  await root.click();
  for (const label of ["build one", "build two"]) {
    await page.getByRole("button", { name: "Branch", exact: true }).click();
    const c = page.getByRole("dialog", { name: "Branch" });
    await c.getByRole("radio", { name: "Build" }).click();
    await c.locator("textarea").fill(`${TAG} ${label}. Do not run commands or create files. Reply with: ${label} complete.`);
    await c.locator("textarea").press("Meta+Enter");
    await expect(c).toBeHidden();
    await root.click();
  }
  await expect(status(card(page, "build two"))).toHaveText(/Queued #1/);
  await page.getByTestId("queue-button").click();
  await expect(page.getByRole("dialog", { name: "Build lane" })).toContainText("Queued #1");
  await expect(status(card(page, "build one"))).toHaveText(/Done/, { timeout: 120_000 });
  await expect(status(card(page, "build two"))).toHaveText(/Done/, { timeout: 120_000 });
});
