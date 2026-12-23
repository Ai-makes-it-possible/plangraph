import { defineConfig } from "@playwright/test"

/** UI_BROWSER names a Chromium executable; without it Playwright uses its own download. */
const executablePath = process.env.UI_BROWSER

export default defineConfig({
  testDir: "tests",
  globalSetup: "./tests/support/build.ts",
  workers: 1,
  forbidOnly: true,
  reporter: [["list"]],
  use: { launchOptions: { args: ["--no-sandbox"], ...(executablePath ? { executablePath } : {}) } },
  projects: [
    { name: "desktop", use: { viewport: { width: 1440, height: 900 } } },
    { name: "laptop", use: { viewport: { width: 1024, height: 768 } } },
    { name: "phone", use: { viewport: { width: 390, height: 844 }, hasTouch: true } },
  ],
})
