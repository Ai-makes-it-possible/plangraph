// What the pages say about files and numbers that are partly there.
import { harbourGroups, harbourItems, plan } from "./support/fixtures.ts"
import { expect, noSidewaysOverflow, test } from "./support/test.ts"

const sample = { cpu_percent: 40, ram_available_bytes: 12e9, disk_free_bytes: 2e11 }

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
  await expect(card).not.toContainText("No runs in the spawner's records.")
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

test("UI-FLOW-TESTS: a page's script loads when the page is opened, and a lost one can be asked for again", async ({ app, page }) => {
  app.files = { "plan.json": plan(harbourItems()), "groups.json": harbourGroups }
  const heading = (name: string) => page.getByRole("heading", { level: 1, name })
  const link = (name: string) => page.getByRole("link", { name, exact: true }).filter({ visible: true })
  await app.open("#/now")
  await expect(heading("Now")).toBeAttached()

  // While the script of a page is on its way, the frame stands and says so.
  let arrive!: () => void
  const held = new Promise<void>((done) => (arrive = done))
  await page.route("**/assets/*.js", async (route) => {
    await held
    await route.continue()
  })
  await link("Pull requests").click()
  await expect(page.getByText("Loading the page…")).toBeVisible()
  await expect(link("Now")).toBeVisible()
  arrive()
  await expect(page.getByText("No data about pull requests yet.")).toBeVisible()
  await page.unroute("**/assets/*.js")

  // A new release has taken the files away while the page was open.
  await page.route("**/assets/*.js", (route) => route.fulfill({ status: 404, body: "" }))
  await link("Projects").click()
  await expect(page.getByText("This page could not be loaded.")).toBeVisible()
  await expect(link("Now")).toBeVisible()
  await page.unroute("**/assets/*.js")
  await page.getByRole("button", { name: "Load again" }).click()
  await expect(page.getByTestId("project-row").first()).toBeVisible()
  expect(page.url()).toMatch(/#\/$/)
  app.problems.splice(0, app.problems.length, ...app.problems.filter((p) => !p.includes("Failed to load resource")))
})
