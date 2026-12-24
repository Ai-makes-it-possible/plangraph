import { defineConfig } from "@playwright/test"

/** The browser's part of `kept::a_save_is_kept`; that test starts the parts and then this. */
const executablePath = process.env.UI_BROWSER

export default defineConfig({
  testDir: "e2e",
  globalSetup: "./tests/support/build.ts",
  workers: 1,
  timeout: 180_000,
  forbidOnly: true,
  reporter: [["list"]],
  use: { launchOptions: { args: ["--no-sandbox"], ...(executablePath ? { executablePath } : {}) } },
})
