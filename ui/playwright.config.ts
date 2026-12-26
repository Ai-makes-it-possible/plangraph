import { defineConfig } from "@playwright/test"

const SIZES = [
  { name: "desktop", use: { viewport: { width: 1440, height: 900 } } },
  { name: "laptop", use: { viewport: { width: 1024, height: 768 } } },
  { name: "phone", use: { viewport: { width: 390, height: 844 }, hasTouch: true } },
]
/** `kept.spec.ts` needs the parts that `kept::a_save_is_kept` starts; only with them is it run, and then alone. */
const PROJECTS = process.env.OWNER_WEB_KEPT_BASE
  ? [{ name: "kept", testMatch: "kept.spec.ts", timeout: 180_000 }]
  : SIZES.map((size) => ({ ...size, testIgnore: "kept.spec.ts" }))

/** UI_BROWSER names a Chromium executable; without it Playwright uses its own download. */
const executablePath = process.env.UI_BROWSER

export default defineConfig({
  testDir: "tests",
  globalSetup: "./tests/support/build.ts",
  workers: 1,
  forbidOnly: true,
  reporter: [["list"]],
  use: { launchOptions: { args: ["--no-sandbox"], ...(executablePath ? { executablePath } : {}) } },
  projects: PROJECTS,
})
