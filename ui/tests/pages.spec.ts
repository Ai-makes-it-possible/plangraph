// What the pages say about files and numbers that are partly there.
import type { Page } from "@playwright/test"
import { harbourGroups, harbourItems, item, plan } from "./support/fixtures.ts"
import { painted } from "./support/painted.ts"
import { expect, noSidewaysOverflow, test } from "./support/test.ts"

const PROJECT = "#/project/harbour"
const phone = (page: Page) => (page.viewportSize()?.width ?? 0) < 640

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
  await expect(card.locator('[aria-label="Agents"]')).toHaveCount(0)
  await expect(card).not.toContainText("0 agents")
  await expect(page.locator("main")).toContainText("The hosts named in plan.json could not be read.")
})

test("a host with some resources keeps the other numbers of the fleet sample", async ({ app, page }) => {
  app.files = {
    "plan.json": plan(harbourItems(), { fleet: { hosts: [{ host_id: "host-one", sample }] } }),
    "agents.json": { hosts: [{ host: "host-one", readable: true, resources: { places: { used: 2, allowed: 3 } }, agents: [] }] },
  }
  await app.open("#/now")
  const card = page.getByTestId("host-card")
  for (const text of ["2 of 3 places", "40 % of CPU in use", "11.18 GiB free", "186.26 GiB free"]) await expect(card).toContainText(text)
  const details = card.getByTestId("host-details")
  await details.locator("summary").click()
  await expect(details.getByText("Disk older sample: 186.26 GiB free, machine size not measured", { exact: true })).toBeVisible()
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

test("UI-FLOW-SCALE: the groups under a phase graph that an address opens are drawn once it is closed", async ({ app, page }) => {
  test.skip(phone(page), "the phone shows the groups as a list")
  // One long group, its last phase far from where the picture of the group begins.
  const name = (n: number) => `P${String(n).padStart(2, "0")}`
  const items = Array.from({ length: 30 }, (_, n) => item("harbour", `I${n}`, "open", name(n), n ? [`I${n - 1}`] : []))
  app.files = {
    "plan.json": plan([...items, item("harbour", "LAST", "open", name(29), ["I29"])]),
    "groups.json": { schema: 1, groups: [{ id: "long", name: "Long", order: 1 }], phases: items.map((_, n) => ({ project: "harbour", phase: name(n), group: "long" })) },
  }
  // What each layout that goes to the worker is made of.
  await page.addInitScript(() => {
    const laid: string[] = []
    Object.assign(window, { laid })
    const post = Worker.prototype.postMessage
    Worker.prototype.postMessage = function (this: Worker, message: { cmd?: string; graph?: { children?: { id: string }[] } }) {
      if (message.cmd === "layout") laid.push(message.graph!.children![0]!.id)
      return post.call(this, message)
    }
  })
  const laid = () => page.evaluate(() => (window as unknown as { laid: string[] }).laid)
  const asked: string[] = []
  page.on("request", (request) => asked.push(request.url()))
  const canvas = () => asked.filter((url) => /GroupCanvas-[^/]*\.js$/.test(url))

  await app.open(`${PROJECT}?open=long&phase=P29&view=graph`)
  await expect(page.getByTestId("item-node")).toHaveCount(2)
  await page.waitForLoadState("networkidle")
  // Only the graph of the phase, which covers the groups, was fetched and laid out.
  expect(canvas()).toEqual([])
  expect(await laid()).toEqual(["harbour:I29"])

  await page.getByRole("button", { name: "Close the phase" }).click()
  await painted(page)
  expect(canvas()).toHaveLength(1)
  expect(await laid()).toContain("p:P00")
  // The picture shows the phase the reader has just left.
  const left = page.locator('[data-testid="phase-node"][data-phase="P29"]')
  await expect(left).toBeInViewport()
  await expect(left).toBeFocused()
})

for (const { script, hash, said, list } of [
  { script: "GroupCanvas", hash: PROJECT, said: "This graph could not be loaded. A newer release may have replaced it.", list: "group-list" },
  { script: "ItemGraph", hash: `${PROJECT}?open=data&phase=STORE&view=graph`, said: "This graph could not be loaded. A newer release may have replaced it.", list: "item-list" },
  { script: "engine", hash: `${PROJECT}?open=data`, said: "The graph could not be laid out:", list: "group-list" },
]) {
  test(`UI-FLOW-LAYOUT: without the script ${script} the list stands, and Load again brings the graph`, async ({ app, page }) => {
    app.files = { "plan.json": plan(harbourItems()), "groups.json": harbourGroups }
    let there = false
    await page.route(new RegExp(`/assets/${script}-[^/]*\\.js$`), (route) => (there ? route.continue() : route.abort()))
    const items = script === "ItemGraph"
    // On the phone the graph of the groups is behind a button.
    const ask = async () => {
      if (phone(page) && !items) await page.getByRole("button", { name: "Show graph" }).click()
    }
    await app.open(hash)
    await ask()
    const where = items ? page.getByTestId("panel") : page.locator("main")
    await expect(where.getByText(said)).toBeVisible()
    await expect(where.getByTestId(list)).toBeVisible()
    there = true
    await where.getByRole("button", { name: "Load again" }).click()
    await ask()
    if (items) await expect(page.getByTestId("item-node").first()).toBeVisible()
    else await painted(page)
    app.problems.splice(0, app.problems.length, ...app.problems.filter((p) => !p.includes("Failed to load resource")))
  })
}
