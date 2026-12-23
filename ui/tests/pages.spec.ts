// What the pages say about files and numbers that are partly there.
import { harbourGroups, harbourItems, plan } from "./support/fixtures.ts"
import { expect, noSidewaysOverflow, test } from "./support/test.ts"

const sample = { cpu_percent: 40, ram_available_bytes: 12e9, disk_free_bytes: 2e11 }
const LOST = "This browser does not keep the order. It is lost when the page is reloaded."

test("a table given as null is a file that could not be read; null agents are said of their host", async ({ app, page }) => {
  app.files = {
    "plan.json": plan(harbourItems(), { fleet: { hosts: null } }),
    "groups.json": { ...harbourGroups, phases: null },
    "agents.json": { hosts: [{ host: "host-one", readable: true, agents: null }] },
  }
  await app.open("#/")
  await expect(page.getByTestId("groups-note")).toContainText("groups.json could not be read")
  await app.open("#/now")
  const card = page.getByTestId("host-card")
  await expect(card).toContainText("Its agents could not be read.")
  await expect(card).not.toContainText("No agent runs.")
  await expect(card).not.toContainText("0 runs")
  await expect(page.locator("main")).toContainText("The hosts named in plan.json could not be read.")
})

test("a host with some resources keeps the other numbers of the fleet sample", async ({ app, page }) => {
  app.files = {
    "plan.json": plan(harbourItems(), { fleet: { hosts: [{ host_id: "host-one", sample }] } }),
    "agents.json": { hosts: [{ host: "host-one", readable: true, resources: { places: { used: 2, allowed: 3 } }, agents: [] }] },
  }
  await app.open("#/now")
  const card = page.getByTestId("host-card")
  for (const text of ["2 of 3 places", "40 % of CPU in use", "12.0 GB free", "200.0 GB free"]) await expect(card).toContainText(text)
  await noSidewaysOverflow(page)
})

test("skipped entries of the list inside the plan are named as of plan.json", async ({ app, page }) => {
  app.files = { "plan.json": plan(harbourItems(), { agents_view: { hosts: [{ host: "host-one", readable: true, agents: [] }, {}] } }) }
  await app.open("#/now")
  await expect(page.locator("main")).toContainText("1 entries of the list of agents in plan.json could not be read")
  await expect(page.locator("main")).not.toContainText("entries of agents.json")
})

test("the list promises to keep the order only where the browser stores it", async ({ app, page }) => {
  app.files = { "plan.json": plan(harbourItems()), "groups.json": harbourGroups }
  await app.open()
  await expect(page.locator("main")).toContainText("your order is kept in this browser")
  await expect(page.locator("main")).not.toContainText(LOST)

  // Storage that takes small values only: the refusal shows with the first change.
  await page.addInitScript(() => {
    const set = Storage.prototype.setItem
    Storage.prototype.setItem = function (key: string, value: string) {
      if (value.length > 4) throw new Error("full")
      set.call(this, key, value)
    }
  })
  await page.reload()
  const rows = page.getByTestId("project-row")
  await expect(rows).toHaveCount(2)
  await rows.first().getByTestId("move-down").click()
  await expect(page.locator("main")).toContainText(LOST)
  await expect(page.locator("main")).not.toContainText("kept in this browser")
  await page.getByRole("link", { name: "Now" }).filter({ visible: true }).click()
  await expect(rows).toHaveCount(0)
  await page.goBack()
  await expect(page.locator("main")).toContainText(LOST)

  // Storage that is blocked: said before the first change.
  await page.addInitScript(() => {
    Storage.prototype.setItem = () => {
      throw new Error("blocked")
    }
  })
  await page.reload()
  await expect(page.locator("main")).toContainText(LOST)
  await noSidewaysOverflow(page)
})
