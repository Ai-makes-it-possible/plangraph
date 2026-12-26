import { item, plan } from "./support/fixtures.ts"
import { expect, noSidewaysOverflow, test, touchTargets } from "./support/test.ts"

const items = [
  item("alpha", "A-1", "open", "SCREENS", [], { priority: 4 }),
  item("alpha", "A-2", "open", "SCREENS", [], { priority: 9 }),
  item("alpha", "A-3", "claimed", "SCREENS"),
  item("alpha", "A-4", "done", "SCREENS"),
  item("alpha", "A-5", "cancelled", "SCREENS"),
  item("field-notes", "F-1", "open", "NOTES"),
  item("harbour", "H-1", "open", "H"),
  item("harbour", "H-2", "open", "H"),
  item("harbour", "H-3", "open", "H"),
  item("paper-trail", "P-1", "done", "PAPER"),
]
const groups = {
  schema: 1,
  groups: [],
  projects: [{ project: "field-notes", order: 1, paused: "waits for the owner" }],
}

const names = (page: import("@playwright/test").Page) =>
  page.getByTestId("project-row").evaluateAll((rows) => rows.map((r) => r.getAttribute("data-project")))

test.beforeEach(({ app }) => {
  app.files = { "plan.json": plan(items), "groups.json": groups }
})

test("UI-FLOW-MODEL: one row per project with counts over the data", async ({ app, page }) => {
  await app.open()
  await expect(page.getByTestId("project-row")).toHaveCount(3)
  expect(await names(page)).toEqual(["field-notes", "harbour", "alpha"])
  const alpha = page.locator('[data-project="alpha"]')
  for (const [id, text] of [["open", "2"], ["running", "1"], ["done", "1"], ["deployed", "Not known"], ["priority", "9"]] as const) {
    await expect(alpha.getByTestId(id)).toHaveText(text)
  }
  await expect(alpha.getByRole("progressbar")).toHaveAttribute("aria-valuenow", "25")
  await expect(page.getByText("stalled")).toHaveCount(0)
  await noSidewaysOverflow(page)
  await touchTargets(page)
})

test("the project and its items distinguish deployment dispositions", async ({ app, page }) => {
  const dispositions = [["pending", "Merged"], ["deployed", "In production"], ["nothing_to_deploy", "Nothing to install"], ["unknown", "Not known"]] as const
  const done = dispositions.map(([deployment_status], i) => item("alpha", `DEP-${i}`, "done", "SCREENS", [], { deployment_status }))
  const total = { done: 4, merged: 1, deployed: 1, nothing_to_deploy: 1, unknown: 1 }
  const zero = { done: 0, merged: 0, deployed: 0, nothing_to_deploy: 0, unknown: 0 }
  app.files["plan.json"] = plan([...items.filter((entry) => entry.key !== "alpha:A-4"), ...done], {
    deployment_progress: { alpha: { total, phases: { SCREENS: total } }, harbour: { total: zero } },
  })
  await page.setViewportSize({ width: page.viewportSize()!.width === 1440 ? 1400 : page.viewportSize()!.width, height: page.viewportSize()!.height })
  await app.open()
  const cell = page.locator('[data-project="alpha"]').getByTestId("deployed")
  await expect(cell).toHaveText("1 recorded")
  await expect(cell).toHaveAttribute("title", "1 in production · 1 merged · 1 nothing to install · 1 not known")
  await expect(page.locator('[data-project="harbour"]').getByTestId("deployed")).toHaveText("0")
  await noSidewaysOverflow(page)
  await page.locator('[data-project="alpha"]').getByRole("link", { name: "alpha" }).click()
  await expect(page.getByTestId("project-deployment")).toHaveText("1 in production · 1 merged · 1 nothing to install · 1 not known")
  await noSidewaysOverflow(page)
  for (const [i, [, label]] of dispositions.entries()) {
    await app.open(`#/project/alpha?phase=SCREENS&item=DEP-${i}`)
    await expect(page.getByTestId("details").getByTestId("deployment-status")).toHaveText(label)
    await noSidewaysOverflow(page)
  }
})

test("a paused project visibly shows its reason in the list", async ({ app, page }) => {
  await app.open()
  const reason = page.locator('[data-project="field-notes"]').getByTestId("paused")
  await expect(reason).toHaveText("paused, waits for the owner")
  await expect(reason).toBeVisible()
})

test("finished projects stand behind a switch that is closed at first", async ({ app, page }) => {
  await app.open()
  const toggle = page.getByRole("button", { name: "Finished projects (1)" })
  await expect(toggle).toHaveAttribute("aria-expanded", "false")
  await expect(page.locator('[data-project="paper-trail"]')).toHaveCount(0)
  await toggle.click()
  await expect(page.locator('[data-project="paper-trail"]')).toBeVisible()
})

test("without groups.json the list still stands and says so", async ({ app, page }) => {
  delete app.files["groups.json"]
  // The script of the list is held back, as on a slow line: the note then stands before its list.
  let release!: () => void
  const held = new Promise<void>((done) => (release = done))
  await page.route("**/assets/ProjectList-*.js", async (route) => {
    await held
    await route.continue()
  })
  await app.open()
  await expect(page.getByTestId("groups-note")).toContainText("No data about groups yet")
  await expect(page.getByText("Loading the page…")).toBeVisible()
  release()
  await expect.poll(() => names(page)).toEqual(["harbour", "alpha", "field-notes"])
})
