import type { Page } from "@playwright/test"
import { chained, harbourGroups, harbourItems, item, plan } from "./support/fixtures.ts"
import { Stub } from "./support/owner.ts"
import { moving, painted, still, viewOf } from "./support/painted.ts"
import { expect, noSidewaysOverflow, test, touchTargets, type App } from "./support/test.ts"

const PROJECT = "#/project/harbour"
const phone = (page: Page) => (page.viewportSize()?.width ?? 0) < 640

test.beforeEach(({ app }) => {
  app.files = { "plan.json": plan(harbourItems()), "groups.json": harbourGroups }
})

/** Opens a project's graph; on the phone that is behind a button. */
async function graph(app: App, page: Page, hash = PROJECT) {
  await app.open(hash)
  if (phone(page)) await page.getByRole("button", { name: "Show graph" }).click()
  await painted(page)
}

/**
 * At rest after its step (see `still`): no two boxes overlap, except a phase inside its area, and
 * the opened level lies inside the view.
 */
async function wellPlaced(page: Page, reached: () => Promise<unknown>, opened?: string) {
  await still(page, reached)
  const problems = await page.evaluate((opened) => {
    const view = document.querySelector('[data-testid="graph"]')!.getBoundingClientRect()
    const boxes = [...document.querySelectorAll<HTMLElement>('[data-testid="graph"] .react-flow__node')].map((n) => ({
      id: n.dataset.id!,
      area: n.classList.contains("react-flow__node-area"),
      r: n.getBoundingClientRect(),
    }))
    const found: string[] = []
    // The opened group and what lies in it; without one, everything.
    const area = boxes.find((b) => b.id === `g:${opened}`)?.r
    const level = boxes.filter(
      (b) => !area || (b.r.left >= area.left - 1 && b.r.right <= area.right + 1 && b.r.top >= area.top - 1 && b.r.bottom <= area.bottom + 1),
    )
    const outside = level.filter(
      ({ r }) => r.left < view.left - 1 || r.right > view.right + 1 || r.top < view.top - 1 || r.bottom > view.bottom + 1,
    ).length
    boxes.forEach((a, i) => {
      for (const b of boxes.slice(i + 1)) {
        const x = Math.min(a.r.right, b.r.right) - Math.max(a.r.left, b.r.left)
        const y = Math.min(a.r.bottom, b.r.bottom) - Math.max(a.r.top, b.r.top)
        const nested = (a.area && !b.area) || (b.area && !a.area)
        if (x > 1 && y > 1 && !(nested && x > Math.min(a.r.width, b.r.width) - 1 && y > Math.min(a.r.height, b.r.height) - 1))
          found.push(`${a.id} overlaps ${b.id}`)
      }
    })
    if (outside > level.length * 0.1) found.push(`${outside} of ${level.length} outside the view`)
    return found
  }, opened)
  expect(problems).toEqual([])
}

const links = (page: Page, tone?: string) =>
  page
    .locator(`[data-testid="link"]${tone ? `[data-tone="${tone}"]` : ""}`)
    .evaluateAll((all) => all.map((l) => `${l.getAttribute("data-source")}>${l.getAttribute("data-target")}`).sort())

test("UI-FLOW-L1: the first view shows only the groups, one arrow per direction", async ({ app, page }) => {
  await graph(app, page)
  await expect(page.getByTestId("group-node")).toHaveCount(3)
  await expect(page.getByTestId("phase-node")).toHaveCount(0)
  const data = page.locator('[data-testid="group-node"][data-group="data"]')
  await expect(data).toContainText("Data")
  await expect(data).toContainText("3missing")
  await expect(data.getByRole("progressbar")).toBeVisible()
  await expect(page.locator('[data-testid="group-node"][data-group="interface"]').getByTestId("needs")).toContainText("1")
  // What no group holds is a line, not a group.
  await expect(page.getByTestId("unsorted")).toHaveText("Not sorted yet: 1")
  // At rest no arrow between groups; the switch shows one per direction.
  expect(await links(page)).toEqual([])
  await page.getByRole("switch", { name: "Show all links" }).click()
  await expect.poll(() => links(page)).toEqual(["g:data>g:interface", "g:data>g:safety"])
  await expect(page.locator('[data-testid="link"][data-source="g:data"][data-target="g:interface"]')).toHaveAttribute("data-count", "2")
  // The switch moves nothing: the move to wait out is that of the first picture.
  await wellPlaced(page, () => painted(page))
})

test("UI-FLOW-L2: a group opens in place and closes by its name, Close all and Escape", async ({ app, page }) => {
  await graph(app, page)
  await page.locator('[data-testid="group-node"][data-group="data"]').click()
  await expect(page.getByTestId("phase-node")).toHaveCount(3)
  await expect(page).toHaveURL(/open=data$/)
  await expect(page.getByTestId("path")).toContainText("Data")
  await expect(page.getByTestId("group-node")).toHaveCount(2)
  await wellPlaced(page, () => painted(page), "data")
  await page.getByRole("button", { name: "Close group Data" }).click()
  await expect(page.getByTestId("phase-node")).toHaveCount(0)

  await page.locator('[data-testid="group-node"][data-group="data"]').click()
  await page.locator('[data-testid="group-node"][data-group="interface"]').click()
  await expect(page.getByTestId("phase-node")).toHaveCount(5)
  await wellPlaced(page, () => painted(page), "interface")
  await page.getByRole("button", { name: "Close all" }).click()
  await expect(page.getByTestId("group-node")).toHaveCount(3)
  // Closing does not move the view; the reader asks for all of it.
  await painted(page)
  const fitted = await moving(page)
  await page.getByRole("button", { name: "Fit the graph" }).click()
  await wellPlaced(page, fitted)

  await page.locator('[data-testid="group-node"][data-group="data"]').click()
  await expect(page.getByTestId("phase-node")).toHaveCount(3)
  await page.keyboard.press("Escape")
  await expect(page.getByTestId("phase-node")).toHaveCount(0)
  await noSidewaysOverflow(page)
})

test("UI-FLOW-TOGGLE: the address keeps what is open, over reload and Back, and Fit keeps the selection", async ({ app, page }) => {
  await graph(app, page)
  await page.locator('[data-testid="group-node"][data-group="data"]').click()
  await page.locator('[data-phase="INDEX"]').click()
  await expect(page.getByTestId("panel")).toBeVisible()
  await expect(page).toHaveURL(/open=data&phase=INDEX$/)
  await page.reload()
  await expect(page.getByTestId("panel").getByRole("heading", { name: "INDEX" })).toBeVisible()
  if (!phone(page)) {
    await painted(page)
    await page.getByRole("button", { name: "Fit the graph" }).click()
    await expect(page.locator('[data-phase="INDEX"][data-testid="phase-node"]')).toHaveAttribute("aria-pressed", "true")
  }
  await page.goBack()
  await expect(page.getByTestId("panel")).toHaveCount(0)
  await expect(page).toHaveURL(/open=data$/)
  await page.goBack()
  await expect(page).toHaveURL(/harbour$/)
})

test("group buttons are in place in the first frame after opening or closing", async ({ app, page }) => {
  app.files = chained(["g0", "g1", "g2"], 30)
  await page.emulateMedia({ reducedMotion: "no-preference" })
  await graph(app, page)
  const button = 'button[data-box="g:g1"]'
  const closedView = await viewOf(page)

  for (const opening of [true, false]) {
    const next = `${button}[aria-expanded="${opening}"]`
    const sample = await page.getByTestId("graph").evaluateHandle((graph, selector) => {
      const position = () => {
        const button = graph.querySelector(selector)
        if (!button?.checkVisibility({ visibilityProperty: true })) return
        const { x, y, width, height } = button.getBoundingClientRect()
        return { x, y, width, height }
      }
      // Sample before paint, starting before the click and without waiting for the ready marker.
      const first = new Promise<NonNullable<ReturnType<typeof position>>>((resolve) => {
        const frame = () => {
          const rect = position()
          if (rect) resolve(rect)
          else requestAnimationFrame(frame)
        }
        requestAnimationFrame(frame)
      })
      return { first, position }
    }, next)
    try {
      await page.locator(`${button}[aria-expanded="${!opening}"]`).click()
      const first = await sample.evaluate((sample) => sample.first)
      await still(page, () => painted(page))
      expect(first, `${opening ? "opened" : "closed"} group button in its first frame`).toEqual(
        await sample.evaluate((sample) => sample.position()),
      )
      if (opening) expect(await viewOf(page)).not.toBe(closedView)
    } finally {
      await sample.dispose()
    }
  }
})

test("UI-FLOW-L3: a phase opens its items, not done first, as a list and as a graph", async ({ app, page }) => {
  await graph(app, page, `${PROJECT}?open=data`)
  await page.locator('[data-phase="STORE"]').click()
  const panel = page.getByTestId("panel")
  await expect(panel.getByTestId("item-row")).toHaveCount(2)
  await expect(panel.getByTestId("item-row").first()).toContainText("STORE-2")
  await panel.getByTestId("item-row").first().click()
  await expect(page).toHaveURL(/item=STORE-2/)
  await panel.getByRole("switch").click()
  await expect(page).toHaveURL(/view=graph/)
  await expect(panel.getByTestId("item-node")).toHaveCount(2)
  await expect(panel.getByTestId("item-note")).toHaveText("All 2 items shown")
  await expect(panel.locator('[data-testid="item-node"][aria-current="true"]')).toHaveAttribute("data-key", "harbour:STORE-2")
  await noSidewaysOverflow(page)
})

test("UI-FLOW-RUNS: a large phase shows 150 items in the graph and says how many are hidden", async ({ app, page }) => {
  const many = Array.from({ length: 170 }, (_, i) => item("harbour", `BULK-${i}`, "open", "STORE", i ? [`BULK-${i - 1}`] : []))
  app.files["plan.json"] = plan(many)
  await app.open(`${PROJECT}?open=data&phase=STORE&view=graph`)
  await expect(page.getByTestId("item-note")).toHaveText("Showing 150 of 170 items · 20 hidden (items not done come first)")
  await expect(page.getByTestId("item-node")).toHaveCount(150)
})

test("UI-FLOW-CONNECTIONS: pointing at a box shows its arrows and fades the rest", async ({ app, page }) => {
  await graph(app, page, `${PROJECT}?open=data`)
  expect(await links(page, "active")).toEqual([])
  await page.locator('[data-phase="STORE"]').focus()
  await page.keyboard.press("ArrowRight")
  await page.keyboard.press("ArrowLeft")
  if (phone(page)) return
  await page.locator('[data-phase="STORE"]').hover()
  await expect.poll(() => links(page, "active")).toEqual(["p:STORE>g:interface", "p:STORE>g:safety", "p:STORE>p:INDEX"])
  await expect(page.locator('.react-flow__node[data-id="p:CACHE"] .box')).toHaveClass(/box-dim/)
  await expect(page.locator('.react-flow__node[data-id="p:INDEX"] .box')).not.toHaveClass(/box-dim/)
})

test("UI-FLOW-NAV: keyboard reaches every box; Enter opens and Escape closes", async ({ app, page }) => {
  await graph(app, page)
  await page.locator('[data-box="g:data"]').focus()
  const reached = new Set(["g:data"])
  for (let i = 0; i < 2; i++) {
    await page.keyboard.press("Tab")
    reached.add((await page.evaluate(() => document.activeElement?.getAttribute("data-box"))) ?? "")
  }
  expect([...reached].sort()).toEqual(["g:data", "g:interface", "g:safety"])
  await page.locator('[data-box="g:data"]').focus()
  await page.keyboard.press("Enter")
  await expect(page.getByTestId("phase-node")).toHaveCount(3)
  await expect(page.locator('[data-box="g:data"]')).toBeFocused()
  await page.keyboard.press("Tab")
  await page.keyboard.press("Enter")
  await expect(page.getByTestId("panel")).toBeVisible()
  await page.keyboard.press("Escape")
  await expect(page.getByTestId("panel")).toHaveCount(0)
  await page.keyboard.press("Escape")
  await expect(page.getByTestId("phase-node")).toHaveCount(0)
})

test("UI-FLOW-NAV: a phase opened by keyboard takes the focus into its panel, and it stays", async ({ app, page }) => {
  await graph(app, page)
  await page.locator('[data-box="g:data"]').focus()
  await page.keyboard.press("Enter")
  await expect(page.getByTestId("phase-node")).toHaveCount(3)
  await painted(page)
  await page.keyboard.press("Tab")
  await page.keyboard.press("Enter")
  const panel = page.getByTestId("panel")
  await expect(panel).toBeVisible()
  await painted(page)
  await page.waitForTimeout(500)
  await expect.poll(() => page.evaluate(() => !!document.activeElement?.closest('[data-testid="panel"]'))).toBe(true)
  await page.keyboard.press("Enter")
  await page.waitForTimeout(300)
  await expect(page.getByTestId("phase-node")).toHaveCount(3)
  await expect(panel).toBeVisible()
})

test("UI-FLOW-NAV: search finds by id and title and jumps to the item", async ({ app, page }) => {
  await app.open()
  await expect(page.getByTestId("project-row")).toHaveCount(2)
  await page.keyboard.press("/")
  await page.keyboard.type("s")
  await expect(page.getByRole("listbox")).toHaveCount(0)
  await page.keyboard.type("creen")
  await expect(page.getByRole("option")).toHaveCount(2)
  await page.keyboard.press("ArrowDown")
  await page.keyboard.press("Enter")
  await expect(page).toHaveURL(/open=interface&phase=SCREENS&item=SCREEN-2$/)
  await expect(page.getByTestId("details")).toContainText("harbour:SCREEN-2")
  await expect(page.getByTestId("path")).toContainText("Projects›harbour›Interface›SCREENS›SCREEN-2")
  await page.getByTestId("path").getByRole("link", { name: "harbour" }).click()
  await expect(page.getByTestId("panel")).toHaveCount(0)
  await page.getByRole("combobox").fill("store 2 task")
  await expect(page.getByRole("option")).toHaveCount(1)
})

test("UI-FLOW-TESTS: the phone shows the groups as a readable list first", async ({ app, page }) => {
  test.skip(!phone(page), "phone only")
  await app.open(PROJECT)
  await expect(page.getByTestId("group-row")).toHaveCount(3)
  await expect(page.getByTestId("graph")).toHaveCount(0)
  await page.locator('[data-testid="group-row"][data-group="data"]').click()
  await expect(page.getByTestId("phase-row")).toHaveCount(3)
  const small = await page.getByTestId("group-list").evaluate((list) =>
    [...list.querySelectorAll("span")]
      .filter((s) => s.childElementCount === 0 && s.textContent!.trim() && !s.closest('[data-testid="needs"], [role="progressbar"]'))
      .filter((s) => Number.parseFloat(getComputedStyle(s).fontSize) < 14 && !/%$/.test(s.textContent!)).length,
  )
  expect(small).toBe(0)
  await noSidewaysOverflow(page)
  await touchTargets(page)
  await page.locator('[data-phase="STORE"]').click()
  const panel = await page.getByTestId("panel").boundingBox()
  expect(panel?.width).toBe(390)
  await touchTargets(page)
})

test("UI-FLOW-LAYOUT: without a working layout worker the reason and a plain list stand", async ({ app, page }) => {
  await page.route("**/elk-worker*", (route) => route.abort())
  await app.open(`${PROJECT}?open=data`)
  if (phone(page)) await page.getByRole("button", { name: "Show graph" }).click()
  await expect(page.getByText(/The graph could not be laid out: .+/)).toBeVisible({ timeout: 15_000 })
  await expect(page.getByRole("button", { name: "Load again" })).toBeVisible()
  await expect(page.getByTestId("group-list")).toBeVisible()
  await expect(page.getByTestId("phase-row")).toHaveCount(3)
  app.problems.splice(0, app.problems.length, ...app.problems.filter((p) => !p.includes("Failed to load resource")))
})

// The scripts of a visit by their names, without the entry that every visit asks for.
const LIST = "ProjectList Progress chevron-right table"
const PAGE = "ProjectPage OwnerMark Progress arrow-left chevron-right clipboard x"
const GRAPH = `${PAGE} GroupCanvas Canvas engine elk-worker.min`

/** Every page by an address of its own, what shows that it stands, the scripts it may ask for, and whether a graph is asked for. */
const PAGES: { name: string; hash: string; stands: (page: Page) => Promise<unknown>; scripts: string; draws?: true; onPhone?: true }[] = [
  { name: "projects", hash: "#/", stands: (page) => expect(page.getByTestId("project-row").first()).toBeVisible(), scripts: LIST },
  {
    name: "profile menu",
    hash: "#/projects",
    stands: async (page) => {
      await page.getByRole("button", { name: "Signed in as Alex" }).click()
      await expect(page.getByTestId("user-panel")).toBeVisible()
      await expect(page.getByTestId("project-row").first()).toBeVisible()
    },
    scripts: LIST,
  },
  { name: "a project", hash: PROJECT, stands: painted, draws: true, scripts: GRAPH },
  { name: "a project with wishes open", hash: `${PROJECT}?wishes=1`, stands: (page) => expect(page.getByRole("table", { name: "Open wishes" })).toBeVisible(), draws: true, scripts: `${GRAPH} ProjectWishes table` },
  { name: "a project without groups", hash: "#/project/field-notes", stands: (page) => expect(page.getByText("No item of this project is in a group.")).toBeVisible(), scripts: PAGE },
  { name: "a project on a phone, as its list", hash: PROJECT, stands: (page) => expect(page.getByTestId("group-list")).toBeVisible(), onPhone: true, scripts: PAGE },
  {
    name: "the graph asked for on a phone",
    hash: PROJECT,
    stands: async (page) => {
      await page.getByRole("button", { name: "Show graph" }).click()
      await painted(page)
    },
    scripts: GRAPH,
    draws: true,
    onPhone: true,
  },
  { name: "a phase as a graph", hash: `${PROJECT}?phase=STORE&view=graph`, stands: (page) => expect(page.getByTestId("item-node").first()).toBeVisible(), draws: true, scripts: `${PAGE} ItemGraph Canvas engine elk-worker.min` },
  { name: "an old link to an item", hash: "#sel=harbour%3ASCREEN-1", stands: (page) => expect(page.getByTestId("details")).toBeVisible(), draws: true, scripts: GRAPH },
  { name: "decisions", hash: "#/decisions", stands: (page) => expect(page.getByRole("heading", { level: 1, name: "Decisions" })).toBeVisible(), scripts: "DecisionsPage" },
  { name: "now", hash: "#/now", stands: (page) => expect(page.getByRole("heading", { level: 1, name: "Now" })).toBeAttached(), scripts: "NowPage OwnerMark Progress Trend usePageOptions" },
  { name: "settings", hash: "#/settings", stands: (page) => expect(page.getByRole("heading", { level: 1, name: "Settings" })).toBeAttached(), scripts: "SettingsPage check usePageOptions" },
  { name: "telemetry", hash: "#/telemetry", stands: (page) => expect(page.getByRole("heading", { level: 1, name: "Telemetry" })).toBeVisible(), scripts: "TelemetryPage Trend usePageOptions x" },
  { name: "pull requests", hash: "#/pulls", stands: (page) => expect(page.getByText("No data about pull requests yet.")).toBeVisible(), scripts: "PullsPage" },
  { name: "questions", hash: "#/questions", stands: (page) => expect(page.getByRole("heading", { level: 1, name: "Questions" })).toBeVisible(), scripts: "QuestionsPage ProjectFilter TaskGuide chevron-right clipboard" },
  { name: "one question", hash: "#/questions/harbour:SCREEN-1", stands: (page) => expect(page.getByTestId("question-view")).toBeVisible(), scripts: "QuestionView PastAnswer TaskGuide arrow-left check clipboard" },
  { name: "history", hash: "#/questions/history", stands: (page) => expect(page.getByRole("heading", { level: 1, name: "Questions" })).toBeVisible(), scripts: "HistoryPage PastAnswer ProjectFilter" },
]

// The sum of all files may reach 1 MB; what a reader's browser loads for one page may not pass 700 kB.
test("UI-FLOW-SCALE: the scripts stay within 700 kB compressed", async ({ app, page }, info) => {
  test.skip(info.project.name !== "desktop", "one check is enough")
  const service = new Stub()
  service.profile = { name: "Alex", colours: "system", order: [], seq: 1 }
  await service.attach(page)
  const wish = item("harbour", "WISH-1", "open", null)
  app.files["plan.json"] = plan([...harbourItems(), wish, item("plangraph", "OWNER-WISHES", "open", null, [wish.key])])
  const { readdir, readFile } = await import("node:fs/promises")
  const { gzipSync } = await import("node:zlib")
  const folder = new URL("../dist/assets/", import.meta.url)
  const scripts = new Map<string, { bytes: number; drawing: boolean }>()
  for (const name of await readdir(folder)) {
    if (!name.endsWith(".js")) continue
    const text = await readFile(new URL(name, folder))
    // The graph library names its boxes so, the layout says this of a worker that fails, and the
    // worker is a script of its own.
    const drawing = name.startsWith("elk-worker") || text.includes("react-flow__renderer") || text.includes("the layout worker did not start")
    scripts.set(name, { bytes: gzipSync(text, { level: 9 }).length, drawing })
  }
  expect([...scripts.values()].reduce((sum, each) => sum + each.bytes, 0)).toBeLessThan(1_000_000)
  const asked = new Set<string>()
  page.on("request", (request) => {
    const name = new URL(request.url()).pathname.split("/").at(-1)!
    if (name.endsWith(".js")) asked.add(name)
  })
  for (const { name, hash, stands, scripts: may, draws = false, onPhone } of PAGES) {
    await page.goto("about:blank")
    await page.setViewportSize(onPhone ? { width: 390, height: 844 } : { width: 1440, height: 900 })
    asked.clear()
    await app.open(hash)
    await stands(page)
    await page.waitForLoadState("networkidle")
    const loaded = [...asked].map((file) => scripts.get(file)!)
    const bytes = loaded.reduce((sum, each) => sum + each.bytes, 0)
    console.log(`UI-FLOW-SCALE ${name}: ${bytes} bytes of ${[...asked].sort().join(" ")}`)
    expect.soft(bytes, name).toBeLessThan(700_000)
    // Exactly these: a script that the page has no use for fails here, also within the bytes.
    expect.soft([...asked].map((file) => file.replace(/-[\w-]{8}\.js$/, "")).sort(), name).toEqual(["index", ...may.split(" ")].sort())
    // The graph library and the layout come only where a graph is asked for.
    expect.soft([loaded.some((each) => each.drawing), [...asked].some((file) => file.startsWith("elk-worker"))], name).toEqual([draws, draws])
  }
})
