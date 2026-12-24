import type { Locator, Page } from "@playwright/test"
import { asked, harbourGroups, harbourItems, item, plan } from "./support/fixtures.ts"
import { painted, still } from "./support/painted.ts"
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

test("G1: an item counted as waiting for the owner says so in its details", async ({ app, page }) => {
  const record = item("harbour", "CHOOSE", "open", "CACHE", [], { kind: "decision", waits_on_operator: true })
  app.files["plan.json"] = plan([...harbourItems(), record])
  await app.open(`${PROJECT}?open=data&phase=CACHE`)
  const panel = page.getByTestId("panel")
  await expect(panel).toContainText("1 waiting · 1 missing")
  await panel.getByTestId("item-row").filter({ hasText: "CHOOSE" }).click()
  await expect(panel.getByTestId("waits")).toContainText("The owner. Nothing is asked yet.")
  await expect(panel.getByTestId("waits")).not.toContainText("can start")
})

test("G6: a project with only cancelled items shows no counts beside its note", async ({ app, page }) => {
  app.files["plan.json"] = plan([item("harbour", "GONE-1", "cancelled", "STORE")])
  await app.open(`${PROJECT}?item=GONE-1`)
  await expect(page.getByTestId("panel").getByTestId("details")).toContainText("harbour:GONE-1")
  await expect(page.getByText("There is nothing to show for this project in the plan.")).toBeVisible()
  await expect(page.getByTestId("project-counts")).toHaveCount(0)
  await expect(page.getByText("0 groups")).toHaveCount(0)
})

test("G2: the counts of the project, an open group and its phases are said as well as shown", async ({ app, page }) => {
  await open(app, page, `${PROJECT}?open=data`)
  const bar = page.getByTestId("project-counts").getByRole("progressbar")
  await expect(bar).toHaveAttribute("aria-valuetext", "4 done · 2 in work · 3 waiting · 3 missing")
  const head = phone(page) ? groupBox(page, "data") : page.locator('[data-testid="group-area"][data-group="data"] button')
  await expect(head).toHaveAccessibleName(/Data.*1 done · 1 in work · 0 waiting · 3 missing/)
  await expect(phaseBox(page, "STORE")).toHaveAccessibleName(/STORE.*1 done.*0 in work.*0 waiting.*1 missing/)
})

test("G4: Tab walks an open group in the order one sees", async ({ app, page }) => {
  await open(app, page, `${PROJECT}?open=interface`)
  const head = phone(page) ? groupBox(page, "interface") : page.locator('[data-testid="group-area"][data-group="interface"] button')
  const seen = await phaseBoxes(page).evaluateAll((all) =>
    all
      .map((el) => ({ name: el.getAttribute("data-phase")!, at: el.getBoundingClientRect() }))
      .sort((a, b) => a.at.y - b.at.y || a.at.x - b.at.x)
      .map((b) => b.name),
  )
  expect(seen).toHaveLength(2)
  const at = () =>
    page.evaluate(() => {
      const el = document.activeElement as HTMLElement
      return el.dataset.phase ?? el.dataset.testid ?? el.textContent
    })
  const walk = async (key: string, steps: number) => {
    const met = []
    for (let i = 0; i < steps; i++) {
      await page.keyboard.press(key)
      met.push(await at())
    }
    return met
  }
  await head.focus()
  expect(await walk("Tab", 3)).toEqual([...seen, "finished-fold"])
  await page.keyboard.press("Enter")
  await expect(phaseBox(page, "THEME")).toBeVisible()
  expect(await walk("Tab", 1)).toEqual(["THEME"])
  // Backwards, over the head, to the line of the unsorted above the groups.
  await head.focus()
  await expect.poll(async () => (await walk("Shift+Tab", 1))[0], { intervals: [0], timeout: 5000 }).toBe("unsorted")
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
  // From before the click until the view is at rest with all of what it asks for in the visible area.
  const step = async (click: string, ...wanted: string[]) => {
    const target = page.locator(click).first()
    await target.waitFor()
    const start = Date.now()
    await target.click()
    const arrived = () =>
      page.waitForFunction(
        (selectors) => {
          const graph = document.querySelector<HTMLElement>('[data-testid="graph"]')
          if (graph && !(graph.dataset.address === location.hash && !graph.dataset.pending && graph.dataset.ready === graph.dataset.scene)) return false
          return selectors.every((selector) => document.querySelector(selector)?.checkVisibility({ checkVisibilityCSS: true }))
        },
        wanted,
        { polling: "raf", timeout: 8_000 },
      )
    // On the phone the list has no view of its own that could still move.
    if (phone(page)) await arrived()
    else await still(page, arrived)
    // Looked at only now: what passed through the area while the view moved does not count.
    const outside = await page.evaluate((selectors) => {
      const area = (document.querySelector('[data-testid="graph"]') ?? document.querySelector('[data-testid="group-list"]')!.parentElement!).getBoundingClientRect()
      return selectors.filter((selector) => {
        const { left, right, top, bottom } = document.querySelector(selector)!.getBoundingClientRect()
        return left < area.left - 1 || right > area.right + 1 || top < area.top - 1 || bottom > Math.min(area.bottom, innerHeight) + 1
      })
    }, wanted)
    expect(outside, `outside the visible area after ${click}`).toEqual([])
    return Date.now() - start
  }
  const node = phone(page) ? "group-row" : "group-node"
  const phase = phone(page) ? "phase-row" : "phase-node"
  const box = (name: string) => `[data-testid="${phase}"][data-phase="${name}"]`
  const times = [
    await step('[data-project="harbour"] a', `[data-testid="${node}"]`),
    await step(`[data-testid="${node}"][data-group="g13"]`, ...["P41", "P55", "P69", "P83", "P97"].map(box)),
    await step('[data-testid="finished-fold"]', ...["P13", "P27"].map(box)),
  ]
  console.log(`3,000 items, ${test.info().project.name}: open the project ${times[0]} ms, a group ${times[1]} ms, its finished phases ${times[2]} ms`)
  await expect(groupBoxes(page)).toHaveCount(phone(page) ? 14 : 13)
  expect(times.filter((ms) => ms >= 1500)).toEqual([])
})

test("G4: what an address alone has opened stays open at the next jump inside the project", async ({ app, page }) => {
  const jump = async (text: string, key: string) => {
    await page.getByRole("combobox").fill(text)
    await page.getByRole("option").first().click()
    await expect(page.getByTestId("details")).toContainText(key)
  }
  await app.open()
  await jump("theme 1 task", "harbour:THEME-1")
  await expect(fold(page)).toHaveAttribute("aria-expanded", "true")
  await jump("store 1 task", "harbour:STORE-1")
  await expect(page).toHaveURL(/done=interface/)
  await expect(phaseBox(page, "THEME")).toHaveCount(1)
})

test("G4: a group that only a phase of the address has opened stays open at the next jump", async ({ app, page }) => {
  await app.open(`${PROJECT}?phase=STORE`)
  await expect(page.getByTestId("panel")).toBeVisible()
  await page.getByRole("combobox").fill("screen 2 task")
  await page.getByRole("option").first().click()
  await expect(page.getByTestId("details")).toContainText("harbour:SCREEN-2")
  await expect(phaseBox(page, "STORE")).toHaveCount(1)
})

test("G4: an address that is written drops the groups that the project does not have", async ({ app, page }) => {
  await app.open(`${PROJECT}?open=gone&done=gone&phase=STORE`)
  await expect(page).toHaveURL(/harbour\?open=data&phase=STORE$/)
  await app.open(`${PROJECT}?open=gone&item=SCREEN-1`)
  await expect(page).toHaveURL(/harbour\?open=interface&phase=SCREENS&item=SCREEN-1$/)
  await app.open(`${PROJECT}?open=gone,interface&done=gone`)
  await fold(page).click()
  await expect(page).toHaveURL(/harbour\?open=interface&done=interface$/)
})

test("G4: a group without a phase in this project is not written, by an item address or a jump", async ({ app, page }) => {
  app.files["groups.json"] = {
    ...groups,
    groups: [...groups.groups, { id: "elsewhere", name: "Elsewhere", order: 9 }],
    phases: [...groups.phases, { project: "field-notes", phase: "NOTES", group: "elsewhere" }],
  }
  await app.open(`${PROJECT}?open=elsewhere&item=SCREEN-1`)
  await expect(page).toHaveURL(/harbour\?open=interface&phase=SCREENS&item=SCREEN-1$/)
  await app.open(`${PROJECT}?open=elsewhere,data&done=elsewhere`)
  await expect(page.getByTestId("project-counts")).toBeVisible()
  await page.getByRole("combobox").fill("screen 2 task")
  await page.getByRole("option").first().click()
  await expect(page).toHaveURL(/harbour\?open=data,interface&phase=SCREENS&item=SCREEN-2$/)
})

test("G4: the group breadcrumb names only a group that has phases in the project", async ({ app, page }) => {
  app.files["groups.json"] = {
    ...groups,
    groups: [...groups.groups, { id: "elsewhere", name: "Elsewhere", order: 9 }],
    phases: [...groups.phases, { project: "harbour", phase: "GONE", group: "elsewhere" }],
  }
  await app.open(`${PROJECT}?phase=GONE`)
  await expect(page.getByTestId("path")).toContainText("harbour")
  await expect(page.getByTestId("path")).toContainText("GONE")
  await expect(page.getByTestId("path").getByRole("link", { name: "Elsewhere" })).toHaveCount(0)
})
