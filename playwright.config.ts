import { defineConfig } from "@playwright/test";

// e2e/collab.spec.ts starts the room and two app servers itself.
export default defineConfig({
  testDir: "e2e",
  timeout: 300_000,
  expect: { timeout: 20_000 },
  workers: 1,
  use: { viewport: { width: 1440, height: 900 } },
});
