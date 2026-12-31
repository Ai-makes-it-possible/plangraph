/** One colour per project on every page, never without the project's name. */
import type { Locator, Page } from "@playwright/test"
import { item, plan, pullRow, pullsFile, stamp } from "./support/fixtures.ts"
import { Stub } from "./support/owner.ts"
import { openAgentRows, expect, noSidewaysOverflow, test, touchTargets } from "./support/test.ts"

const asked = {
  waits_on_operator: true,
  choices: { options: [{ id: "yes", label: "Yes", consequence: "It is done." }, { id: "no", label: "No", consequence: "It stays." }] },
}
// The harbour is the older project, the orchard the later one.
const items = [
  item("harbour", "BUILD-1", "claimed", "BUILD", [], { ...asked, title: "Build the pier", created_at: "2030-01-01T00:00:00Z" }),
  item("orchard", "PICK-1", "open", "PICK", ["harbour:BUILD-1"], { ...asked, title: "Pick the pears", created_at: "2030-01-05T00:00:00Z" }),
  item("orchard", "PICK-2", "open", "PICK", [], { ...asked, title: "Pick the plums", created_at: "2030-01-06T00:00:00Z" }),
]
const agents = {
  generated_at: stamp(60),
  hosts: [{ host: "host-one", readable: true, agents: [{ name: "w1", runtime: "claude", item: "orchard:PICK-1", state: "working", age_s: 60 }], failed_sources: [] }],
}
const pulls = pullsFile([pullRow(11, { items: ["orchard:PICK-1"], opened_at: stamp(3600), waits_for: "in_queue", detail: "1", queue_position: 1 })], {})

test.beforeEach(({ app }) => {
  app.files = { "plan.json": plan(items), "groups.json": { schema: 1, groups: [] }, "agents.json": agents, "pull-requests.json": pulls }
})

/** The colour of the one mark in `place`; the name of its project stands in the same place. */
async function colourIn(place: Locator, project: string) {
  const mark = place.locator(`[data-testid="project-mark"][data-of="${project}"]`).first()
  await expect(mark).toBeVisible()
  await expect(place).toContainText(project)
  return mark.evaluate((el) => getComputedStyle(el).backgroundColor)
}
const rowOf = (page: Page, key: string) => page.locator(`[data-testid="question"][data-key="${key}"]`)

test("a project has one colour on every page, with its name beside it", async ({ app, page }) => {
  await app.open("#/questions")
  const harbour = await colourIn(rowOf(page, "harbour:BUILD-1"), "harbour")
  const orchard = await colourIn(rowOf(page, "orchard:PICK-2"), "orchard")
  expect(orchard).not.toBe(harbour)
  const edge = await rowOf(page, "orchard:PICK-2").getByRole("link").evaluate((el) => getComputedStyle(el).borderLeftColor)
  expect(edge).toBe(orchard)
  await noSidewaysOverflow(page)
  await touchTargets(page)

  const seen: string[] = []
  await rowOf(page, "orchard:PICK-2").getByRole("link").click()
  seen.push(await colourIn(page.getByTestId("question-view").locator("header"), "orchard"))
  await app.open("#/")
  seen.push(await colourIn(page.locator('[data-testid="project-row"][data-project="orchard"]'), "orchard"))
  await app.open("#/project/orchard?open=other&item=PICK-1")
  seen.push(await colourIn(page.getByTestId("path"), "orchard"))
  seen.push(await colourIn(page.getByTestId("details").locator("header"), "orchard"))
  await noSidewaysOverflow(page)
  await app.open("#/now")
  await openAgentRows(page)
  const work = page.getByTestId("run").getByRole("link").filter({ hasText: "orchard" })
  await expect(work.getByText("orchard", { exact: true })).toBeVisible()
  seen.push(await colourIn(work, "orchard"))
  await app.open("#/pulls")
  seen.push(await colourIn(page.getByTestId("pull-row"), "orchard"))
  await noSidewaysOverflow(page)
  await page.getByRole("combobox").fill("pears")
  seen.push(await colourIn(page.getByRole("option"), "orchard"))
  expect(seen).toEqual(seen.map(() => orchard))
})

test("the questions can be narrowed to one project, by pointer and by keyboard", async ({ app, page }) => {
  await new Stub().attach(page)
  await app.open("#/questions")
  const filters = page.getByRole("group", { name: "Project" })
  await expect(filters.getByRole("button")).toHaveText([/^harbour\s*1$/, /^orchard\s*2$/])
  const orchard = filters.getByRole("button", { name: /^orchard/ })
  await orchard.click()
  await expect(orchard).toHaveAttribute("aria-pressed", "true")
  await expect(rowOf(page, "harbour:BUILD-1")).toHaveCount(0)
  await expect(rowOf(page, "orchard:PICK-2")).toBeVisible()
  // The number in the menu is of everything that waits.
  await expect(page.getByTestId("question-count").filter({ visible: true })).toHaveText("3")
  // The choice is still there after a question was opened and left.
  await rowOf(page, "orchard:PICK-2").getByRole("link").click()
  await page.getByRole("link", { name: "All questions" }).click()
  await expect(orchard).toHaveAttribute("aria-pressed", "true")
  await orchard.press("Enter")
  await expect(orchard).toHaveAttribute("aria-pressed", "false")
  await expect(rowOf(page, "harbour:BUILD-1")).toBeVisible()
  await touchTargets(page)
})
