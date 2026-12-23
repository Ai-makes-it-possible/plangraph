import type { Locator, Page } from "@playwright/test"
import { asked, harbourGroups, harbourItems, item, plan } from "./support/fixtures.ts"
import { painted } from "./support/painted.ts"
import { expect, noSidewaysOverflow, test, touchTargets, type App } from "./support/test.ts"

const PROJECT = "#/project/harbour"
const phone = (page: Page) => (page.viewportSize()?.width ?? 0) < 640

/** The harbour with a group that is finished as a whole and stands first in the file. */
const groups = {
  ...harbourGroups,
  groups: [{ id: "old", name: "First works", order: 0 }, ...harbourGroups.groups],
  phases: harbourGroups.phases.map((p) => (p.phase === "AUDIT" ? { ...p, group: "old" } : p)),
}

test.beforeEach(({ app }) => {
  app.files = { "plan.json": plan(harbourItems()), "groups.json": groups }
})

const groupBox = (page: Page, id: string) => page.locator(`[data-testid="${phone(page) ? "group-row" : "group-node"}"][data-group="${id}"]`)
const groupBoxes = (page: Page) => page.getByTestId(phone(page) ? "group-row" : "group-node")
const phaseBoxes = (page: Page) => page.getByTestId(phone(page) ? "phase-row" : "phase-node")
const phaseBox = (page: Page, name: string) => page.locator(`[data-testid="${phone(page) ? "phase-row" : "phase-node"}"][data-phase="${name}"]`)
const fold = (page: Page) => page.getByTestId("finished-fold")
const line = (page: Page) => page.getByTestId("unsorted")

async function open(app: App, page: Page, hash = PROJECT) {
  await app.open(hash)
  await expect(page.getByTestId("project-counts")).toBeVisible()
  if (!phone(page)) await painted(page)
}

/** The four counts and the bar of one box. */
async function shows(box: Locator, [done, work, waiting, missing]: number[]) {
  const words = [`${done} done`, `${work} in work`, `${waiting} waiting`, `${missing} missing`]
  for (const word of words) await expect(box).toContainText(new RegExp(word.replace(" ", " ?")))
  await expect(box.getByRole("progressbar")).toBeVisible()
}

test("G1: groups, phases and the project show a bar and four counts with words", async ({ app, page }) => {
  await open(app, page)
  await shows(page.getByTestId("project-counts"), [4, 2, 3, 3])
  await expect(page.getByTestId("legend")).toContainText("waits for the owner")
  await shows(groupBox(page, "data"), [1, 1, 0, 3])
  await shows(groupBox(page, "interface"), [1, 1, 2, 0])
  await groupBox(page, "data").click()
  await shows(phaseBox(page, "STORE"), [1, 0, 0, 1])
  await shows(phaseBox(page, "INDEX"), [0, 1, 0, 1])
  await phaseBox(page, "INDEX").click()
  await shows(page.getByTestId("panel"), [0, 1, 0, 1])
})

test("G3 and G5: a project opens with groups closed, a finished one last and grey", async ({ app, page }) => {
  await open(app, page)
  await expect(phaseBoxes(page)).toHaveCount(0)
  await expect(groupBoxes(page)).toHaveCount(4)
  expect(await groupBoxes(page).evaluateAll((all) => all.map((g) => g.getAttribute("data-group")))).toEqual(["data", "interface", "safety", "old"])
  const old = phone(page) ? page.locator('li[data-item="old"]') : groupBox(page, "old")
  await expect(old).toHaveAttribute("data-hue", "-1")
  expect(Number(await groupBox(page, "old").evaluate((el) => getComputedStyle(el).opacity))).toBeLessThan(1)
  await groupBox(page, "data").click()
  await expect(phaseBoxes(page)).toHaveCount(3)
  await expect(page.getByTestId("item-row")).toHaveCount(0)
  await phaseBox(page, "STORE").click()
  await expect(page.getByTestId("item-row")).toHaveCount(2)
})

test("G4: the finished phases of a group are one line that opens, and stays open over a reload", async ({ app, page }) => {
  await open(app, page, `${PROJECT}?open=interface`)
  await expect(fold(page)).toHaveText("1 finished phase")
  await expect(fold(page)).toHaveAttribute("aria-expanded", "false")
  await expect(phaseBox(page, "THEME")).toHaveCount(0)
  await expect(phaseBoxes(page)).toHaveCount(2)
  await fold(page).focus()
  await page.keyboard.press("Enter")
  await expect(phaseBox(page, "THEME")).toBeVisible()
  await expect(fold(page)).toBeFocused()
  await expect(page).toHaveURL(/open=interface&done=interface$/)
  await page.reload()
  await expect(phaseBox(page, "THEME")).toBeVisible()
  await fold(page).click()
  await expect(phaseBox(page, "THEME")).toHaveCount(0)
  await noSidewaysOverflow(page)
})

test("G4: an address of a finished phase opens the line, and closing the line closes the phase", async ({ app, page }) => {
  // On the phone the phase is a page of its own, over the project's counts.
  await app.open(`${PROJECT}?open=interface&phase=THEME`)
  await expect(page.getByTestId("panel").getByTestId("item-row")).toContainText(["THEME-1"])
  await expect(fold(page)).toHaveAttribute("aria-expanded", "true")
  if (phone(page)) return
  await fold(page).click()
  await expect(page.getByTestId("panel")).toHaveCount(0)
  await expect(phaseBox(page, "THEME")).toHaveCount(0)
})

test("G6: one line opens what is not sorted yet, by keyboard, and closes it", async ({ app, page }) => {
  app.files["plan.json"] = plan([...harbourItems(), item("harbour", "LOOSE-2", "open", "NOWHERE")])
  await open(app, page)
  await expect(line(page)).toHaveText("Not sorted yet: 2")
  await expect(groupBox(page, "other")).toHaveCount(0)
  await line(page).focus()
  await page.keyboard.press("Enter")
  const panel = page.getByTestId("panel")
  await expect(panel.getByRole("heading", { level: 2 })).toHaveText("Not sorted yet")
  await expect(panel.getByTestId("item-row")).toContainText(["LOOSE-2", "LOOSE-1"])
  await expect(page.getByTestId("path")).toContainText("harbour›Not sorted yet")
  await panel.getByTestId("item-row").first().click()
  await expect(panel.getByTestId("details")).toContainText("harbour:LOOSE-2")
  await page.keyboard.press("Escape")
  await expect(panel.getByTestId("item-row")).toHaveCount(2)
  await page.keyboard.press("Escape")
  await expect(panel).toHaveCount(0)
  await expect(line(page)).toHaveAttribute("aria-expanded", "false")
})

test("G6: the line says that something in it waits for the owner", async ({ app, page }) => {
  app.files["plan.json"] = plan([...harbourItems(), item("harbour", "LOOSE-2", "open", "NOWHERE", [], asked)])
  await open(app, page)
  await expect(line(page).getByTestId("needs")).toContainText("1 waits for the owner")
})

test("G6: an address of an unsorted item opens the list; without such items there is no line", async ({ app, page }) => {
  await app.open(`${PROJECT}?item=LOOSE-1`)
  await expect(page.getByTestId("panel").getByTestId("details")).toContainText("harbour:LOOSE-1")
  app.files["plan.json"] = plan(harbourItems().filter((i) => i.id !== "LOOSE-1"))
  await app.open()
  await page.reload()
  await open(app, page)
  await expect(line(page)).toHaveCount(0)
})

test("G2: readable and in reach in the dark and at the width of the screen", async ({ app, page }) => {
  await page.emulateMedia({ colorScheme: "dark" })
  await open(app, page, `${PROJECT}?open=interface&done=interface`)
  await shows(groupBox(page, "data"), [1, 1, 0, 3])
  await noSidewaysOverflow(page)
  if (phone(page)) await touchTargets(page)
  else expect((await fold(page).boundingBox())!.height).toBeGreaterThan(20)
  expect((await line(page).boundingBox())!.height).toBeGreaterThanOrEqual(39.5)
})

test("14 groups, 100 phases and 3,000 items stay fast", async ({ app, page }) => {
  const items = Array.from({ length: 3000 }, (_, i) =>
    item("harbour", `I${i}`, i % 100 < 40 ? "done" : "open", `P${i % 100}`, i >= 100 ? [`I${i - 100}`] : []),
  )
  const names = Array.from({ length: 14 }, (_, g) => `g${g}`)
  app.files = {
    "plan.json": plan(items),
    "groups.json": {
      schema: 1,
      groups: names.map((id, order) => ({ id, name: `Group ${order}`, order })),
      phases: Array.from({ length: 100 }, (_, p) => ({ project: "harbour", phase: `P${p}`, group: `g${p % 14}` })),
    },
  }
  await app.open()
  await expect(page.getByTestId("project-row")).toHaveCount(1)
  const step = async (click: string, wanted: string) => {
    await page.locator(click).first().click()
    const start = Date.now()
    await expect(page.locator(wanted).first()).toBeVisible()
    return Date.now() - start
  }
  const node = phone(page) ? "group-row" : "group-node"
  const phase = phone(page) ? "phase-row" : "phase-node"
  const times = [
    await step('[data-project="harbour"] a', `[data-testid="${node}"]`),
    await step(`[data-testid="${node}"][data-group="g13"]`, `[data-testid="${phase}"]`),
    await step('[data-testid="finished-fold"]', `[data-testid="${phase}"][data-phase="P13"]`),
  ]
  await expect(groupBoxes(page)).toHaveCount(phone(page) ? 14 : 13)
  expect(times.filter((ms) => ms >= 1500)).toEqual([])
})
