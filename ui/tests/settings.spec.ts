import { stamp } from "./support/fixtures.ts"
import { expect, noSidewaysOverflow, test, touchTargets } from "./support/test.ts"

const row = (id: string, over: Record<string, unknown> = {}) => ({
  id,
  subject: "Places and limits",
  name: `Writers on ${id}`,
  value: "3",
  default: null,
  hidden: false,
  file: "deploy/feeder/policy.toml",
  line: 41,
  hosts: id,
  projects: "all",
  in_force: "yes",
  running: "3",
  reason: null,
  answered_at: stamp(60),
  ...over,
})

const settings = () => ({
  schema: 1,
  generated_at: stamp(90),
  faults: ["hosts.json: could not be read"],
  settings: [
    row("alpha"),
    row("beta", { in_force: "no", running: "2" }),
    row("gamma", { in_force: "unknown", running: null, reason: "the timer is not active", answered_at: stamp(7200) }),
    row("delta", { value: "hidden", running: "hidden", hidden: true, name: `A very long name ${"word-".repeat(50)}` }),
    row("route", { subject: "Routes", name: "Models of route auto", value: `vendor/${"long-model-".repeat(20)}` }),
  ],
})

test("WEB-NEXT-SETTINGS: settings by subject with source, scope and whether they are in force", async ({ app, page }) => {
  app.files["settings.json"] = settings()
  await app.open()
  await page.getByRole("link", { name: "Settings", exact: true }).filter({ visible: true }).click()
  await expect(page).toHaveURL(/#\/settings$/)
  await expect(page.getByTestId("path")).toHaveText("Settings")
  const rows = page.getByTestId("setting")
  const beta = rows.filter({ hasText: "Writers on beta" })
  await expect(beta).toContainText("Differs: the service runs with 2")
  await expect(beta).toContainText("deploy/feeder/policy.toml line 41")
  await expect(beta).toContainText("Computers: beta")
  await expect(beta).toContainText("Projects: all")
  await expect(rows.filter({ hasText: "Writers on gamma" })).toContainText("Unknown: the timer is not active. Last answer 2 h 0 min ago.")
  await expect(rows.first()).toContainText("Writers on beta")
  await expect(page.locator("main")).toContainText("hosts.json: could not be read")
  // Routes are many, so their group waits to be opened.
  await expect(rows.filter({ hasText: "Models of route auto" })).toBeHidden()
  await page.getByText("Routes (1)").click()
  await expect(rows.filter({ hasText: "Models of route auto" })).toBeVisible()
  await noSidewaysOverflow(page)
  await touchTargets(page)

  const search = page.getByRole("searchbox", { name: "Search settings" })
  await search.fill("route auto")
  await expect(rows).toHaveCount(1)
  await expect(rows).toBeVisible()
  await search.fill("nothing at all")
  await expect(page.locator("main")).toContainText("No setting matches.")
  await search.fill("")
  await page.getByRole("button", { name: "Only what differs (1)" }).click()
  await expect(rows).toHaveCount(1)
  await expect(rows).toContainText("Writers on beta")
  await noSidewaysOverflow(page)
  await touchTargets(page)
})

test("WEB-NEXT-SETTINGS: without the file the page says so", async ({ app, page }) => {
  await app.open("#/settings")
  await expect(page.getByRole("heading", { level: 1, name: "Settings" })).toBeAttached()
  await expect(page.locator("main")).toContainText("No data about settings yet.")
})

test("WEB-NEXT-SETTINGS: opening the page again reads the file again", async ({ app, page }) => {
  await app.open("#/settings")
  await expect(page.locator("main")).toContainText("No data about settings yet.")
  // The next publication puts the file there.
  app.files["settings.json"] = settings()
  const nav = (name: string) => page.getByRole("link", { name, exact: true }).filter({ visible: true }).click()
  await nav("Now")
  await nav("Settings")
  await expect(page.getByTestId("setting").filter({ hasText: "Writers on alpha" })).toBeVisible()
})
