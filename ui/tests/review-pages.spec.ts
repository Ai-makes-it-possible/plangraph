// Browser review findings about published data, evidence and safe text.
import { harbourGroups, harbourItems, plan, pullRow, pullsFile, stamp } from "./support/fixtures.ts"
import { expect, noSidewaysOverflow, openAgentRows, test } from "./support/test.ts"

const sample = { cpu_percent: 40, ram_available_bytes: 12e9, disk_free_bytes: 2e11 }
const pulls = (over: Record<string, unknown> = {}) => pullsFile([pullRow(11, { items: ["harbour:STORE-1"] })], over)

test("23: pages stand without the files they do not need", async ({ app, page }) => {
  app.files = { "pull-requests.json": pulls(), "agents.json": { hosts: [{ host: "host-one", readable: true, agents: [{ item: "harbour:STORE-1" }] }] } }
  await app.open("#/pulls")
  await expect(page.locator("main")).toContainText("No data about the plan yet. Items are not linked.")
  await expect(page.getByTestId("pull-row")).toContainText("harbour:STORE-1")
  await app.open("#/now")
  await openAgentRows(page)
  await expect(page.getByTestId("run")).toContainText("Item harbour:STORE-1")

  app.files["plan.json"] = plan(harbourItems())
  await page.route("**/groups.json", () => {})
  await app.open("#/pulls")
  await page.reload()
  await expect(page.getByTestId("pull-row")).toContainText("Add the frame")
  await app.open("#/now")
  await openAgentRows(page)
  await expect(page.getByTestId("run")).toContainText("store 1 task")
})

test("25: evidence without a repository gets no link", async ({ app, page }) => {
  const items = harbourItems()
  items.find((i) => i.key === "harbour:STORE-1")!.evidence = [{ kind: "commit", ref: { sha: "0123456789abcdef" } }]
  app.files = { "plan.json": plan(items), "groups.json": harbourGroups, "pull-requests.json": pulls() }
  await app.open("#sel=harbour:STORE-1")
  await expect(page.getByTestId("evidence")).toContainText("commit 0123456")
  await page.waitForTimeout(300)
  await expect(page.getByTestId("evidence").getByRole("link")).toHaveCount(0)
})

test("27: the hosts of the fleet stand without any list of agents, and an old list says its age", async ({ app, page }) => {
  const fleet = { hosts: [{ host_id: "host-one", sample }] }
  app.files = { "plan.json": plan(harbourItems(), { fleet }), "agents.json": "{" }
  await app.open("#/now")
  await expect(page.locator("main")).toContainText("agents.json could not be read.")
  await expect(page.getByTestId("host-card")).toContainText("40 %")

  app.files = { "plan.json": plan(harbourItems(), { agents_view: { generated_at: stamp(7200), hosts: [{ host: "host-old", readable: true, agents: [] }] } }) }
  await page.reload()
  await expect(page.locator("main")).toContainText("No agents.json. This is the older list inside the plan.")
  await expect(page.getByText("2 h 0 min ago", { exact: true })).toBeVisible()
})

test("29: a list that was never complete is not an empty one", async ({ app, page }) => {
  app.files = { "plan.json": plan(harbourItems()), "pull-requests.json": pulls({ error: "boom", last_good_at: null, pull_requests: [] }) }
  await app.open("#/pulls")
  await expect(page.locator("main")).toContainText("How many pull requests are open is not known.")
  await expect(page.locator("main")).not.toContainText("No open pull request.")
  app.files["pull-requests.json"] = pulls({ pull_requests: [{ title: "no number" }] })
  await page.reload()
  await expect(page.locator("main")).toContainText("1 entries of pull-requests.json could not be read")
  await expect(page.locator("main")).not.toContainText("No open pull request.")
})

test("40: text that looks like markup stays text, also in the dark", async ({ app, page }) => {
  await page.emulateMedia({ colorScheme: "dark" })
  const items = harbourItems()
  const markup = '<img src="x" onerror="window.hit = 1"><b>bold</b>'
  Object.assign(items.find((i) => i.key === "harbour:STORE-1")!, { title: markup, description: markup, done_criteria: markup })
  app.files = { "plan.json": plan(items), "groups.json": harbourGroups }
  await app.open("#sel=harbour:STORE-1")
  const details = page.getByTestId("details")
  await expect(details.getByRole("heading", { level: 3 })).toHaveText(markup)
  await expect(details.locator("p", { hasText: markup })).toHaveCount(2)
  await expect(details.locator("img, b")).toHaveCount(0)
  expect(await page.evaluate(() => (window as unknown as { hit?: number }).hit)).toBeUndefined()
  // Light text on a dark ground.
  const light = await details.getByRole("heading", { level: 3 }).evaluate((el) => {
    const context = document.createElement("canvas").getContext("2d")!
    const brightness = (colour: string) => {
      context.fillStyle = colour
      context.fillRect(0, 0, 1, 1)
      const [r, g, b] = context.getImageData(0, 0, 1, 1).data
      return (r! + g! + b!) / 765
    }
    return { text: brightness(getComputedStyle(el).color), ground: brightness(getComputedStyle(document.body).backgroundColor) }
  })
  expect(light.text).toBeGreaterThan(0.7)
  expect(light.ground).toBeLessThan(0.3)
})

test("WEB-NEXT-NOW: what each host uses and may use, and when it was last reached", async ({ app, page }) => {
  const resources = {
    cores: { used: 3.5, allowed: 6, total: 12 },
    memory_gb: { used: 10, allowed: 24, total: 32 },
    disk_gb: { used: 400, allowed: 700, total: 900 },
    places: { used: 2, allowed: 3 },
  }
  const agents = {
    generated_at: stamp(60),
    hosts: [
      { host: "alpha", host_id: "alpha-1", readable: true, last_contact_at: stamp(300), resources, agents: [] },
      { host: "beta", readable: false, reason: "unreadable", last_contact_at: stamp(7200), resources: { cores: { used: null, allowed: null, total: 8 } }, agents: [] },
    ],
  }
  app.files = { "plan.json": plan(harbourItems(), { fleet: { hosts: [{ host_id: "alpha-1", sample }] } }), "agents.json": agents }
  await app.open("#/now")
  const cards = page.getByTestId("host-card")
  await expect(cards).toHaveCount(2)
  const alpha = cards.filter({ has: page.getByRole("heading", { name: "alpha" }) })
  for (const text of ["3.5 of 6 cores, machine has 12", "10 of 24 GiB memory, machine has 32 GiB", "400 of 700 GiB disk, machine has 900 GiB", "2 of 3 places", "Last contact 5 min ago"]) {
    await expect(alpha).toContainText(text)
  }
  await alpha.getByTestId("host-details").locator("summary").click()
  await expect(alpha.getByRole("progressbar")).toHaveCount(4)
  await expect(alpha.getByRole("progressbar").first()).toHaveAttribute("aria-valuenow", "58")
  const beta = cards.filter({ has: page.getByRole("heading", { name: "beta" }) })
  const betaDetails = beta.getByTestId("host-details")
  await expect(betaDetails).toHaveJSProperty("open", false)
  await betaDetails.locator(":scope > summary").click()
  await expect(betaDetails.getByText("Last contact 2 h 0 min ago")).toBeVisible()
  await expect(betaDetails.getByText("Cores not measured, machine has 8")).toBeVisible()
  await expect(betaDetails.getByText("Places not measured")).toBeVisible()
  await expect(beta.getByRole("progressbar")).toHaveCount(0)
  await noSidewaysOverflow(page)
})
