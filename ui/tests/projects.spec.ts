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
  for (const [id, text] of [["open", "2"], ["running", "1"], ["done", "1"], ["deployed", "–"], ["priority", "9"]] as const) {
    await expect(alpha.getByTestId(id)).toHaveText(text)
  }
  await expect(alpha.getByTestId("deployed")).toHaveAttribute("title", "not recorded yet")
  await expect(alpha.getByRole("progressbar")).toHaveAttribute("aria-valuenow", "25")
  await expect(page.locator('[data-project="field-notes"]').getByTestId("paused")).toHaveText("paused, waits for the owner")
  await expect(page.getByText("stalled")).toHaveCount(0)
  await noSidewaysOverflow(page)
  await touchTargets(page)
})

test("finished projects stand behind a switch that is closed at first", async ({ app, page }) => {
  await app.open()
  const toggle = page.getByRole("button", { name: "Finished projects (1)" })
  await expect(toggle).toHaveAttribute("aria-expanded", "false")
  await expect(page.locator('[data-project="paper-trail"]')).toHaveCount(0)
  await toggle.click()
  await expect(page.locator('[data-project="paper-trail"]')).toBeVisible()
})

test("UI-FLOW-NAV: the order is moved by button and keyboard and kept over a reload", async ({ app, page }) => {
  await app.open()
  await page.getByRole("button", { name: "Move alpha up" }).click()
  expect(await names(page)).toEqual(["field-notes", "alpha", "harbour"])
  await page.keyboard.press("Enter")
  expect(await names(page)).toEqual(["alpha", "field-notes", "harbour"])
  // The top row cannot move up, so the focus goes to its other button.
  await expect(page.getByRole("button", { name: "Move alpha down" })).toBeFocused()
  await page.reload()
  await expect(page.getByTestId("project-row")).toHaveCount(3)
  expect(await names(page)).toEqual(["alpha", "field-notes", "harbour"])
})

test("the order is moved by drag", async ({ app, page }, info) => {
  test.skip(info.project.name === "phone", "drag is for a pointer; the phone has the buttons")
  await app.open()
  await page.locator('[data-project="alpha"]').dragTo(page.locator('[data-project="field-notes"]'))
  expect(await names(page)).toEqual(["alpha", "field-notes", "harbour"])
})

test("without groups.json the list still stands and says so", async ({ app, page }) => {
  delete app.files["groups.json"]
  await app.open()
  await expect(page.getByTestId("groups-note")).toContainText("No data about groups yet")
  expect(await names(page)).toEqual(["harbour", "alpha", "field-notes"])
})
