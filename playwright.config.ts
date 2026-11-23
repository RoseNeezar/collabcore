import { defineConfig } from "@playwright/test";

export default defineConfig({
  testDir: "e2e",
  timeout: 240_000,
  expect: { timeout: 15_000 },
  workers: 1,
  use: { baseURL: "http://127.0.0.1:5317", viewport: { width: 1440, height: 900 } },
  webServer: {
    command: "npm run dev",
    url: "http://127.0.0.1:5317",
    reuseExistingServer: true,
    timeout: 60_000,
  },
});
