import { item, plan } from "./support/fixtures.ts"
import { expect, noSidewaysOverflow, test, touchTargets } from "./support/test.ts"

const ago = (s: number) => new Date(Date.now() - s * 1000).toISOString()

const items = [item("alpha", "BUILD-1", "claimed", "BUILD", [], { title: "Build the frame" })]

const agents = () => ({
  generated_at: ago(60),
  hosts: [
    {
      host: "host-one",
      readable: true,
      reason: null,
      collected_at: ago(120),
      failed_sources: [{ source: "sessions", reason: "unreadable" }],
      agents: [
        { host: "host-one", name: "w1", runtime: "claude", model: "model-a", item: "alpha:BUILD-1", state: "working", age_s: 3700 },
        { host: "host-one", name: "w2", runtime: "spawner-run", model: "model-with-a-very-long-name/that-goes-on-and-on-and-on", item: null, state: "blocked", age_s: 5 },
      ],
    },
    { host: "host-two", readable: false, reason: "not_collected", collected_at: ago(3 * 3600 + 60), agents: [] },
    { host: "host-three", readable: true, collected_at: ago(30), agents: [] },
  ],
})

const fleet = { hosts: [{ host_id: "host-one", sample: { cpu_percent: 40, ram_available_bytes: 12e9, disk_free_bytes: 2e11 } }] }

test("WEB-NEXT-NOW: one card per host with its runs, load and failed sources", async ({ app, page }) => {
  app.files = { "plan.json": plan(items, { fleet }), "agents.json": agents() }
  await app.open("#/now")
  const cards = page.getByTestId("host-card")
  await expect(cards).toHaveCount(3)
  const one = cards.filter({ has: page.getByRole("heading", { name: "host-one" }) })
  await expect(one.getByTestId("run")).toHaveCount(2)
  const run = one.getByTestId("run").filter({ hasText: "model-a" }).filter({ hasText: "BUILD-1" })
  await expect(run).toContainText("Claude session")
  await expect(run).toContainText("Build the frame")
  await expect(run).toContainText("1 h 1 min")
  await expect(run).toContainText("Working")
  await expect(one.getByTestId("load")).toContainText("40 %")
  await expect(one.getByTestId("load")).toContainText("12.0 GB")
  await expect(one.getByTestId("load")).toContainText("200.0 GB")
  await expect(one).toContainText("Not read: sessions")
  const two = cards.filter({ has: page.getByRole("heading", { name: "host-two" }) })
  await expect(two).toContainText("Its agents have not been collected.")
  await expect(two).toContainText("Last data 3 h 1 min old")
  await expect(two.getByTestId("load")).toContainText("not measured")
  await expect(cards.filter({ hasText: "host-three" })).toContainText("No agent runs.")
  await noSidewaysOverflow(page)
  await touchTargets(page)

  await run.getByRole("link").click()
  await expect(page).toHaveURL(/#\/project\/alpha\?.*item=BUILD-1$/)
  await expect(page.getByTestId("details")).toContainText("Build the frame")
})

test("WEB-NEXT-NOW: an older list in the plan that cannot be read is named, not called absent", async ({ app, page }) => {
  app.files = { "plan.json": plan(items, { agents_view: { hosts: null } }) }
  await app.open("#/now")
  await expect(page.locator("main")).toContainText("The list of agents in plan.json could not be read.")
  await expect(page.locator("main")).not.toContainText("No data about agents yet.")
})

test("WEB-NEXT-NOW: without agents.json the plan's older view is shown, without either a sentence", async ({ app, page }) => {
  const view = { generated_at: ago(60), hosts: [{ host: "host-old", readable: false, reason: "unreadable", agents: [] }] }
  app.files = { "plan.json": plan(items, { agents_view: view }) }
  await app.open("#/now")
  await expect(page.getByTestId("host-card")).toContainText("Its state could not be read.")
  await expect(page.getByTestId("host-card")).toContainText("Age of its last data unknown")

  app.files = { "plan.json": plan(items) }
  await app.open("#/now")
  await page.reload()
  await expect(page.locator("main")).toContainText("No data about agents yet.")
})

test("WEB-NEXT-NOW: a broken agents.json is said, not shown as an error page", async ({ app, page }) => {
  app.files = { "plan.json": plan(items), "agents.json": "not json" }
  await app.open("#/now")
  await expect(page.locator("main")).toContainText("agents.json could not be read.")
})
