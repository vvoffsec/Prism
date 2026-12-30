import { defineConfig } from "@playwright/test";
export default defineConfig({
  testDir: "tests",
  testMatch: "**/*.spec.ts",
  workers: 1,
  timeout: 60000,
  use: {
    baseURL: "http://127.0.0.1:1425",
    channel: "msedge",
    viewport: { width: 1240, height: 780 },
  },
  webServer: {
    command: "npm run dev:webview -- --port 1425",
    url: "http://127.0.0.1:1425",
    reuseExistingServer: false,
  },
});
