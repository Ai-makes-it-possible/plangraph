// Browser tests of the review findings; the number or letter in a title is the finding's.
import type { Page } from "@playwright/test"
import { harbourGroups, harbourItems, item, plan } from "./support/fixtures.ts"
import { painted } from "./support/painted.ts"
import { expect, noSidewaysOverflow, test, type App } from "./support/test.ts"

const PROJECT = "#/project/harbour"
const phone = (page: Page) => (page.viewportSize()?.width ?? 0) < 640
const ago = (s: number) => new Date(Date.now() - s * 1000).toISOString()
const harbour = () => ({ "plan.json": plan(harbourItems()), "groups.json": harbourGroups })

/** Groups of `phases` phases without dependencies between them, `each` items in a phase. */
function wide(groups: number, phases: number, each = 1, title = "task") {
  const items = Array.from({ length: groups }, (_, g) =>
    Array.from({ length: phases }, (_, p) =>
      Array.from({ length: each }, (_, i) =>
        item("harbour", `G${g}P${p}-${i}`, "open", `G${g}P${p}`, i ? [`G${g}P${p}-${i - 1}`] : g ? [`G${g - 1}P${p}-0`] : [], { title: `${title} ${i}` }),
      ),
    ),
  ).flat(2)
  const table = {
    schema: 1,
    groups: Array.from({ length: groups }, (_, g) => ({ id: `g${g}`, name: `Group number ${g}`, order: g + 1 })),
    phases: Array.from({ length: groups }, (_, g) => Array.from({ length: phases }, (_, p) => ({ project: "harbour", phase: `G${g}P${p}`, group: `g${g}` }))).flat(),
  }
  return { "plan.json": plan(items), "groups.json": table }
}

async function graph(app: App, page: Page, hash = PROJECT) {
  await app.open(hash)
  if (phone(page)) await page.getByRole("button", { name: "Show graph" }).click()
  await painted(page)
}

/** Zoom, and the point of the picture in the middle of the graph. */
const looking = (page: Page) =>
  page.evaluate(() => {
    const view = document.querySelector('[data-testid="graph"]')!.getBoundingClientRect()
    const m = new DOMMatrix(getComputedStyle(document.querySelector('[data-testid="graph"] .react-flow__viewport')!).transform)
    return { zoom: m.a, x: (view.width / 2 - m.e) / m.a, y: (view.height / 2 - m.f) / m.a }
  })

const within = (page: Page, selector: string, container = '[data-testid="graph"]') =>
  page.evaluate(
    ([selector, container]) => {
      const outer = document.querySelector(container!)!.getBoundingClientRect()
      const r = document.querySelector(selector!)!.getBoundingClientRect()
      return r.left >= outer.left - 1 && r.right <= outer.right + 1 && r.top >= outer.top - 1 && r.bottom <= outer.bottom + 1
    },
    [selector, container],
  )

/** Drags the empty ground of the graph. */
async function pan(page: Page, dx: number, dy: number) {
  const view = (await page.getByTestId("graph").first().boundingBox())!
  await page.mouse.move(view.x + 6, view.y + view.height - 6)
  await page.mouse.down()
  await page.mouse.move(view.x + 6 + dx, view.y + view.height - 6 + dy, { steps: 5 })
  await page.mouse.up()
}

test("1: a panel that opens or closes and a window that changes keep centre and zoom", async ({ app, page }) => {
  test.skip(phone(page), "on the phone the panel lies over the graph")
  app.files = harbour()
  await graph(app, page, `${PROJECT}?open=data`)
  await pan(page, 60, -40)
  const before = await looking(page)
  await page.locator('[data-testid="phase-node"][data-phase="CACHE"]').click()
  await expect(page.getByTestId("panel")).toBeVisible()
  await page.waitForTimeout(500)
  // The click moves only as far as the phase needs; it never zooms.
  expect((await looking(page)).zoom).toBeCloseTo(before.zoom, 3)
  const open = await looking(page)
  await page.getByRole("button", { name: "Close the phase" }).click()
  await page.waitForTimeout(500)
  const closed = await looking(page)
  expect(closed.zoom).toBeCloseTo(open.zoom, 3)
  expect(Math.abs(closed.x - open.x)).toBeLessThan(2)
  expect(Math.abs(closed.y - open.y)).toBeLessThan(2)
  const size = page.viewportSize()!
  await page.setViewportSize({ width: size.width - 120, height: size.height - 80 })
  await page.waitForTimeout(500)
  const smaller = await looking(page)
  expect(smaller.zoom).toBeCloseTo(closed.zoom, 3)
  expect(Math.abs(smaller.x - closed.x)).toBeLessThan(2)
  expect(Math.abs(smaller.y - closed.y)).toBeLessThan(2)
})

test("2: a phase deep in a group keeps the group's name at the top edge", async ({ app, page }) => {
  test.skip(phone(page), "on the phone the phase is a page of its own")
  await page.setViewportSize({ width: page.viewportSize()!.width, height: 560 })
  app.files = wide(2, 36)
  await graph(app, page)
  await page.locator('[data-testid="group-node"][data-group="g0"]').click()
  await expect(page.getByTestId("phase-node")).toHaveCount(36)
  await painted(page)
  await page.waitForTimeout(350)
  // The reader moves down to the last row and takes a phase there.
  const last = page.locator('[data-testid="phase-node"][data-phase="G0P9"]')
  for (let i = 0; i < 8 && !(await within(page, '[data-phase="G0P9"]')); i++) await pan(page, 0, -200)
  await last.click()
  await expect(page.getByTestId("panel")).toBeVisible()
  await page.waitForTimeout(500)
  expect(await within(page, '[data-phase="G0P9"]')).toBe(true)
  const named = page.getByTestId("pinned-name").filter({ hasText: "Group number 0" })
  await expect(named).toBeVisible()
  const [bar, view, box] = await Promise.all([named.boundingBox(), page.getByTestId("graph").first().boundingBox(), last.boundingBox()])
  expect(Math.abs(bar!.y - view!.y)).toBeLessThan(2)
  expect(box!.y).toBeGreaterThanOrEqual(bar!.y + bar!.height - 1)
})

test("3: every box the arrow keys reach is on screen", async ({ app, page }) => {
  app.files = wide(2, 12)
  await graph(app, page, `${PROJECT}?open=g0`)
  const view = (await page.getByTestId("graph").first().boundingBox())!
  await page.mouse.move(view.x + view.width / 2, view.y + view.height / 2)
  for (let i = 0; i < 4; i++) await page.mouse.wheel(0, -200)
  await page.waitForTimeout(300)
  await page.locator('[data-phase="G0P0"]').focus()
  const reached = new Set<string>()
  for (const key of ["ArrowRight", "ArrowRight", "ArrowRight", "ArrowDown", "ArrowDown", "ArrowDown", "ArrowLeft", "ArrowUp"]) {
    await page.keyboard.press(key)
    await page.waitForTimeout(300)
    reached.add(await page.evaluate(() => document.activeElement!.getAttribute("data-box")!))
    const seen = await page.evaluate(() => {
      const view = document.querySelector('[data-testid="graph"]')!.getBoundingClientRect()
      const r = document.activeElement!.getBoundingClientRect()
      return r.left >= view.left - 1 && r.top >= view.top - 1 && r.left < view.right - 40 && r.top < view.bottom - 30
    })
    expect(seen).toBe(true)
  }
  expect(reached.size).toBeGreaterThan(2)
})

test("4: the graph of a large phase is never smaller than readable text", async ({ app, page }) => {
  const many = Array.from({ length: 170 }, (_, i) => item("harbour", `BULK-${i}`, "open", "STORE", i ? [`BULK-${i - 1}`] : []))
  app.files = { "plan.json": plan(many), "groups.json": harbourGroups }
  await app.open(`${PROJECT}?open=data&phase=STORE&view=graph`)
  const panel = page.getByTestId("panel")
  await expect(panel.getByTestId("item-node")).toHaveCount(150)
  const measure = () =>
    panel.evaluate((panel) => {
      const view = panel.querySelector('[data-testid="graph"]')!.getBoundingClientRect()
      const zoom = new DOMMatrix(getComputedStyle(panel.querySelector(".react-flow__viewport")!).transform).a
      const nodes = [...panel.querySelectorAll('[data-testid="item-node"]')].map((n) => n.getBoundingClientRect())
      const sizes = [...panel.querySelectorAll('[data-testid="item-node"] span')]
        .filter((s) => s.childElementCount === 0 && s.textContent!.trim())
        .map((s) => Number.parseFloat(getComputedStyle(s).fontSize) * zoom)
      return { smallest: Math.min(...sizes), shown: nodes.filter((r) => r.right > view.left && r.left < view.right && r.bottom > view.top && r.top < view.bottom).length }
    })
  await expect.poll(async () => (await measure()).smallest).toBeGreaterThanOrEqual(11.9)
  expect((await measure()).shown).toBeGreaterThan(0)
  await panel.getByRole("button", { name: "Fit the graph" }).click()
  await page.waitForTimeout(350)
  expect((await measure()).smallest).toBeGreaterThanOrEqual(11.9)
  expect((await measure()).shown).toBeGreaterThan(0)
})

test("4: a copied address with an open group starts at that group, readable", async ({ app, page }) => {
  app.files = wide(3, 36)
  await graph(app, page, `${PROJECT}?open=g1`)
  await page.waitForTimeout(300)
  expect((await looking(page)).zoom).toBeGreaterThanOrEqual(12 / 14 - 0.001)
  await expect(page.locator('[data-testid="group-area"][data-group="g1"] [data-testid="group-name"]')).toBeInViewport()
})

test("5: boxes never lie on one another while a group opens", async ({ app, page }) => {
  app.files = wide(4, 7)
  await graph(app, page)
  await page.evaluate(() => {
    const seen = window as unknown as { overlaps: number }
    seen.overlaps = 0
    const check = () => {
      const boxes = [...document.querySelectorAll('.react-flow__node[data-id^="g:"]')].map((n) => n.getBoundingClientRect())
      boxes.forEach((a, i) =>
        boxes.slice(i + 1).forEach((b) => {
          if (Math.min(a.right, b.right) - Math.max(a.left, b.left) > 1 && Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top) > 1) seen.overlaps++
        }),
      )
      requestAnimationFrame(check)
    }
    check()
  })
  await page.locator('[data-testid="group-node"][data-group="g0"]').click()
  await expect(page.getByTestId("phase-node")).toHaveCount(7)
  await painted(page)
  await page.waitForTimeout(400)
  expect(await page.evaluate(() => (window as unknown as { overlaps: number }).overlaps)).toBe(0)
})

test("6, 34: what the phone panel covers cannot be reached with the keyboard", async ({ app, page }) => {
  test.skip(!phone(page), "on a wider screen the panel stands beside")
  app.files = harbour()
  await app.open(`${PROJECT}?open=data`)
  await page.locator('[data-testid="phase-row"][data-phase="STORE"]').focus()
  await page.keyboard.press("Enter")
  const panel = page.getByTestId("panel")
  await expect(panel).toBeVisible()
  const where = () =>
    page.evaluate(() => {
      const held = document.activeElement!
      if (held.closest('[data-testid="panel"]')) return "panel"
      return held.closest('[data-testid="group-list"]') ? "covered" : "outside"
    })
  await expect.poll(where).toBe("panel")
  for (let i = 0; i < 14; i++) {
    await page.keyboard.press("Tab")
    expect(await where()).not.toBe("covered")
    await page.keyboard.press("Shift+Tab")
    expect(await where()).not.toBe("covered")
    await page.keyboard.press("Tab")
  }
  await panel.getByRole("button", { name: "Close the phase" }).click()
  await expect(page.locator('[data-testid="phase-row"][data-phase="STORE"]')).toBeFocused()
})

test("8, 9: clicks made while the layout is held end in the last one", async ({ app, page }) => {
  app.files = harbour()
  let release!: () => void
  const held = new Promise<void>((done) => (release = done))
  await page.route("**/elk-worker*", async (route) => {
    await held
    await route.continue()
  })
  await app.open(PROJECT)
  if (phone(page)) await page.getByRole("button", { name: "Show graph" }).click()
  const card = (id: string) => page.locator(`[data-testid="group-node"][data-group="${id}"]`)
  await card("data").click()
  await expect(page).toHaveURL(/open=data$/)
  // Not painted: the group the address names is still closed.
  await expect(page.getByTestId("phase-node")).toHaveCount(0)
  await card("interface").click()
  await expect(page).toHaveURL(/open=data,interface$/)
  release()
  await painted(page)
  await expect(page.getByTestId("graph")).toHaveAttribute("data-open", "data,interface")
  await expect(page.getByTestId("phase-node")).toHaveCount(6)
})

test("14: coming back from a late item of a large phase draws one page of the list", async ({ app, page }) => {
  const many = Array.from({ length: 450 }, (_, i) => item("harbour", `BULK-${1000 + i}`, "open", "STORE"))
  app.files = { "plan.json": plan(many), "groups.json": harbourGroups }
  await app.open(`${PROJECT}?open=data&phase=STORE&item=BULK-1449`)
  await page.getByRole("button", { name: "All items of the phase" }).click()
  const rows = page.getByTestId("item-row")
  await expect(page.locator('[data-testid="item-row"][aria-current="true"]')).toBeInViewport()
  expect(await rows.count()).toBeLessThanOrEqual(100)
  await page.getByRole("button", { name: /earlier of 400/ }).click()
  await expect(rows).toHaveCount(150)
})

test("15: without a layout the panel shows the items as a list", async ({ app, page }) => {
  app.files = harbour()
  await page.route("**/elk-worker*", (route) => route.abort())
  await app.open(`${PROJECT}?phase=STORE&view=graph&open=data`)
  const panel = page.getByTestId("panel")
  await expect(panel.getByText(/The graph could not be laid out/)).toBeVisible({ timeout: 15_000 })
  await expect(panel.getByTestId("item-row")).toHaveCount(2)
  app.problems.splice(0, app.problems.length, ...app.problems.filter((p) => !p.includes("Failed to load resource")))
})

test("16, 33: the phase of an address that names an item follows the item", async ({ app, page }) => {
  app.files = harbour()
  await app.open(PROJECT)
  await expect(page.getByTestId("path")).toContainText("harbour")
  await page.evaluate(() => (location.hash = "#/project/harbour?open=data&phase=CACHE&item=SCREEN-1"))
  const length = await page.evaluate(() => history.length)
  await expect(page).toHaveURL(/open=data,interface&phase=SCREENS&item=SCREEN-1$/)
  await expect(page.getByTestId("path")).toContainText("Interface›SCREENS›SCREEN-1")
  expect(await page.evaluate(() => history.length)).toBe(length)
  await page.getByRole("button", { name: "All items of the phase" }).click()
  await expect(page.locator('[data-testid="item-row"][data-key="harbour:SCREEN-1"]')).toBeVisible()

  // Without the groups file the item stands under its track.
  app.files = { "plan.json": plan(harbourItems()) }
  await app.open("#/project/harbour?phase=CACHE&item=SCREEN-1")
  await page.reload()
  await expect(page).toHaveURL(/phase=SCREENS&item=SCREEN-1$/)
})

const sample = { cpu_percent: 40, ram_available_bytes: 12e9, disk_free_bytes: 2e11 }
const pulls = (over: Record<string, unknown> = {}) => ({
  schema: 1,
  generated_at: ago(90),
  repository: "owner/plan",
  last_good_at: ago(90),
  error: null,
  pull_requests: [{ number: 11, title: "Add the frame", url: "https://github.com/owner/plan/pull/11", items: ["harbour:STORE-1"], waits_for: "draft" }],
  ...over,
})

test("23: pages stand without the files they do not need", async ({ app, page }) => {
  app.files = { "pull-requests.json": pulls(), "agents.json": { hosts: [{ host: "host-one", readable: true, agents: [{ item: "harbour:STORE-1" }] }] } }
  await app.open("#/pulls")
  await expect(page.locator("main")).toContainText("No data about the plan yet. Items are not linked.")
  await expect(page.getByTestId("pull-row")).toContainText("harbour:STORE-1")
  await app.open("#/now")
  await expect(page.getByTestId("run")).toContainText("Item harbour:STORE-1")

  app.files["plan.json"] = plan(harbourItems())
  await page.route("**/groups.json", () => {})
  await app.open("#/pulls")
  await page.reload()
  await expect(page.getByTestId("pull-row")).toContainText("Add the frame")
  await app.open("#/now")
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

  app.files = { "plan.json": plan(harbourItems(), { agents_view: { generated_at: ago(7200), hosts: [{ host: "host-old", readable: true, agents: [] }] } }) }
  await page.reload()
  await expect(page.locator("main")).toContainText("No agents.json. This is the older list inside the plan. Agents as of 2 h 0 min ago.")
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

test("32: Enter right after typing takes a result of what was typed", async ({ app, page }) => {
  app.files = harbour()
  await app.open()
  const box = page.getByRole("combobox")
  await box.fill("store")
  await expect(page.getByRole("option").first()).toContainText("STORE-2")
  // Typing and Enter in one turn of the page, before the list is drawn again.
  await box.evaluate((input: HTMLInputElement) => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "lock")
    input.dispatchEvent(new Event("input", { bubbles: true }))
    input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }))
  })
  await expect(page).toHaveURL(/item=LOCK-1$/)
})

test("35, 36: with 6000 items every step is done within 1.5 s, also without groups.json", async ({ app, page }) => {
  test.skip(page.viewportSize()!.width < 1280, "one screen is enough")
  const files = wide(8, 30, 25)
  const times: Record<string, number> = {}
  /** From a click until what it asks for is painted. */
  const step = (name: string, click: string, done: string) =>
    page
      .evaluate(
        async ([click, done]) => {
          const start = performance.now()
          document.querySelector<HTMLElement>(click!)!.click()
          const ready = () => {
            const [selector, open] = done!.split("|")
            const found = document.querySelector<HTMLElement>(selector!)
            if (!found) return false
            if (open === undefined) return true
            return !found.dataset.pending && found.dataset.ready === found.dataset.scene && found.dataset.open === open
          }
          while (!ready() && performance.now() - start < 10_000) await new Promise(requestAnimationFrame)
          return performance.now() - start
        },
        [click, done],
      )
      .then((ms) => (times[name] = Math.round(ms)))

  app.files = files
  await app.open()
  await expect(page.getByTestId("project-row")).toHaveCount(1)
  await step("project", '[data-project="harbour"] a', '[data-testid="graph"]|')
  await step("group", '[data-testid="group-node"][data-group="g1"]', '[data-testid="graph"]|g1')
  await step("second group", '[data-testid="group-node"][data-group="g2"]', '[data-testid="graph"]|g1,g2')
  await step("phase", '[data-testid="phase-node"][data-phase="G1P0"]', '[data-testid="item-row"]')

  app.files = { "plan.json": files["plan.json"] }
  await app.open()
  await page.reload()
  await expect(page.getByTestId("project-row")).toHaveCount(1)
  await step("project without groups", '[data-project="harbour"] a', '[data-testid="graph"]|')
  await step("group without groups", '[data-testid="group-node"][data-group="other"]', '[data-testid="graph"]|other')
  console.log("steps with 6000 items, ms:", JSON.stringify(times))
  expect(Object.entries(times).filter(([, ms]) => ms >= 1500)).toEqual([])
})

test("38: an order that storage does not take lasts while the page does", async ({ app, page }) => {
  await page.addInitScript(() => {
    Storage.prototype.setItem = () => {
      throw new Error("full")
    }
  })
  app.files = harbour()
  await app.open()
  const names = () => page.getByTestId("project-row").evaluateAll((rows) => rows.map((r) => r.getAttribute("data-project")))
  await expect(page.getByTestId("project-row")).toHaveCount(2)
  const before = await names()
  await page.getByRole("button", { name: `Move ${before[1]} up` }).click()
  await page.getByRole("link", { name: "Now" }).filter({ visible: true }).click()
  await expect(page.getByTestId("project-row")).toHaveCount(0)
  await page.goBack()
  await expect(page.getByTestId("project-row")).toHaveCount(2)
  expect(await names()).toEqual([...before].reverse())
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

test("40: the page works where storage refuses to be read and written", async ({ app, page }) => {
  await page.addInitScript(() => {
    const refuse = () => {
      throw new Error("blocked")
    }
    Storage.prototype.getItem = refuse
    Storage.prototype.setItem = refuse
  })
  app.files = harbour()
  await app.open()
  await expect(page.getByTestId("project-row")).toHaveCount(2)
  await graph(app, page)
  const all = page.getByRole("switch", { name: "Show all links" })
  await all.click()
  await expect(all).toHaveAttribute("aria-checked", "true")
  await expect.poll(() => page.getByTestId("link").count()).toBeGreaterThan(0)
  await noSidewaysOverflow(page)
})

test("A: on the phone an opened group stands at the top of the list, its phases below", async ({ app, page }) => {
  test.skip(!phone(page), "phone list")
  app.files = wide(6, 4)
  await app.open(PROJECT)
  const row = (id: string) => page.locator(`[data-testid="group-row"][data-group="${id}"]`)
  const atTop = async (id: string) => {
    await expect
      .poll(() =>
        page.evaluate((id) => {
          const list = document.querySelector('[data-testid="group-list"]')!.parentElement!.getBoundingClientRect()
          const group = document.querySelector(`[data-testid="group-row"][data-group="${id}"]`)!
          const first = group.parentElement!.querySelector('[data-testid="phase-row"]')?.getBoundingClientRect()
          const top = group.getBoundingClientRect().top - list.top
          return top >= -1 && top <= 24 && !!first && first.top >= list.top && first.bottom <= list.bottom
        }, id),
      )
      .toBe(true)
  }
  // The first, one in the middle, and the last, each by a tap.
  for (const id of ["g0", "g3", "g5"]) {
    await row(id).click()
    await atTop(id)
  }
  // Back closes the last one again; the one opened before it stands at the top.
  await page.goBack()
  await atTop("g3")
  for (const hash of [`${PROJECT}?open=g4`, `${PROJECT}?open=g0,g5`, `${PROJECT}?open=g1`]) {
    await app.open(hash)
    await atTop(hash.split(",").at(-1)!.split("=").at(-1)!)
  }
})

test("B: the phases of an open group keep the distance of its sides from the title bar", async ({ app, page }) => {
  app.files = harbour()
  await graph(app, page, `${PROJECT}?open=data`)
  const gap = await page.evaluate(() => {
    const area = document.querySelector('[data-testid="group-area"]')!
    const head = area.querySelector("button")!.getBoundingClientRect()
    const phases = [...document.querySelectorAll('[data-testid="phase-node"]')].map((p) => p.getBoundingClientRect())
    return { top: Math.min(...phases.map((p) => p.top)) - head.bottom, side: Math.min(...phases.map((p) => p.left)) - head.left }
  })
  expect(gap.side).toBeGreaterThan(5)
  expect(gap.top).toBeGreaterThanOrEqual(gap.side - 1)
})

test("WEB-NEXT-NOW: what each host uses and may use, and when it was last reached", async ({ app, page }) => {
  const resources = {
    cores: { used: 3.5, allowed: 6, total: 12 },
    memory_gb: { used: 10, allowed: 24, total: 32 },
    disk_gb: { used: 400, allowed: 700, total: 900 },
    places: { used: 2, allowed: 3 },
  }
  const agents = {
    generated_at: ago(60),
    hosts: [
      { host: "alpha", host_id: "alpha-1", readable: true, last_contact_at: ago(300), resources, agents: [] },
      { host: "beta", readable: false, reason: "unreadable", last_contact_at: ago(7200), resources: { cores: { used: null, allowed: null, total: 8 } }, agents: [] },
    ],
  }
  app.files = { "plan.json": plan(harbourItems(), { fleet: { hosts: [{ host_id: "alpha-1", sample }] } }), "agents.json": agents }
  await app.open("#/now")
  const cards = page.getByTestId("host-card")
  await expect(cards).toHaveCount(2)
  const alpha = cards.filter({ has: page.getByRole("heading", { name: "alpha" }) })
  for (const text of ["3.5 of 6 cores, machine has 12", "10 of 24 GB memory, machine has 32", "400 of 700 GB disk, machine has 900", "2 of 3 places", "Last contact 5 min ago"]) {
    await expect(alpha).toContainText(text)
  }
  await expect(alpha.getByRole("progressbar")).toHaveCount(4)
  await expect(alpha.getByRole("progressbar").first()).toHaveAttribute("aria-valuenow", "58")
  const beta = cards.filter({ has: page.getByRole("heading", { name: "beta" }) })
  await expect(beta).toContainText("Last contact 2 h 0 min ago")
  await expect(beta).toContainText("Cores not measured, machine has 8")
  await expect(beta).toContainText("Places not measured")
  await expect(beta.getByRole("progressbar")).toHaveCount(0)
  await noSidewaysOverflow(page)
})
