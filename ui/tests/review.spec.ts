// Browser tests of the review findings; the number or letter in a title is the finding's.
import type { Page } from "@playwright/test"
import { harbourGroups, harbourItems, item, plan } from "./support/fixtures.ts"
import { graphEvents, looking, pan, panDownTo, within } from "./support/graph-drag.ts"
import { moving, painted, still } from "./support/painted.ts"
import { expect, noSidewaysOverflow, test, type App } from "./support/test.ts"

const PROJECT = "#/project/harbour"
const phone = (page: Page) => (page.viewportSize()?.width ?? 0) < 640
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

test("1: a panel that opens or closes and a window that changes keep centre and zoom", async ({ app, page }) => {
  test.skip(phone(page), "on the phone the panel lies over the graph")
  app.files = harbour()
  await graph(app, page, `${PROJECT}?open=data`)
  await pan(page, 60, -40)
  const before = await looking(page)
  const revealed = await moving(page)
  await page.locator('[data-testid="phase-node"][data-phase="CACHE"]').click()
  await expect(page.getByTestId("panel")).toBeVisible()
  await still(page, revealed)
  // The click moves only as far as the phase needs; it never zooms.
  expect((await looking(page)).zoom).toBeCloseTo(before.zoom, 3)
  const open = await looking(page)
  const widened = await moving(page)
  await page.getByRole("button", { name: "Close the phase" }).click()
  await expect(page.getByTestId("panel")).toHaveCount(0)
  await still(page, widened)
  const closed = await looking(page)
  expect(closed.zoom).toBeCloseTo(open.zoom, 3)
  expect(Math.abs(closed.x - open.x)).toBeLessThan(2)
  expect(Math.abs(closed.y - open.y)).toBeLessThan(2)
  const size = page.viewportSize()!
  const resized = await moving(page)
  await page.setViewportSize({ width: size.width - 120, height: size.height - 80 })
  await still(page, resized)
  const smaller = await looking(page)
  expect(smaller.zoom).toBeCloseTo(closed.zoom, 3)
  expect(Math.abs(smaller.x - closed.x)).toBeLessThan(2)
  expect(Math.abs(smaller.y - closed.y)).toBeLessThan(2)
})

test("2: a phase deep in a group keeps the group's name at the top edge", async ({ app, page }, info) => {
  test.skip(phone(page), "on the phone the phase is a page of its own")
  await page.setViewportSize({ width: page.viewportSize()!.width, height: 560 })
  app.files = wide(2, 36)
  await graph(app, page)
  await page.locator('[data-testid="group-node"][data-group="g0"]').click()
  await expect(page.getByTestId("phase-node")).toHaveCount(36)
  await still(page, () => painted(page))
  // The reader moves down to the last row and takes a phase there.
  const last = page.locator('[data-testid="phase-node"][data-phase="G0P9"]')
  const events = await graphEvents(page)
  const revealed = await (async () => {
    try {
      await panDownTo(page, last)
      expect(await within(page, '[data-phase="G0P9"]')).toBe(true)
      const view = await moving(page)
      await last.click()
      await expect(page.getByTestId("panel")).toBeVisible()
      return view
    } catch (error) {
      const trace = JSON.stringify(await events().catch(() => []), null, 2)
      console.log(`Graph pointer events:\n${trace}`)
      await info.attach("graph pointer events", {
        body: trace,
        contentType: "application/json",
      })
      throw error
    }
  })()
  await still(page, revealed)
  expect(await within(page, '[data-phase="G0P9"]')).toBe(true)
  const named = page.getByTestId("pinned-name").filter({ hasText: "Group number 0" })
  await expect(named).toBeVisible()
  const [bar, view, box] = await Promise.all([named.boundingBox(), page.getByTestId("graph").first().boundingBox(), last.boundingBox()])
  expect(Math.abs(bar!.y - view!.y)).toBeLessThan(2)
  expect(box!.y).toBeGreaterThanOrEqual(bar!.y + bar!.height - 1)
})

/** The box with the focus starts inside the graph. */
const focusSeen = (page: Page) =>
  page.evaluate(() => {
    const view = document.querySelector('[data-testid="graph"]')!.getBoundingClientRect()
    const r = document.activeElement!.getBoundingClientRect()
    return r.left >= view.left - 1 && r.top >= view.top - 1 && r.left < view.right - 40 && r.top < view.bottom - 30
  })

test("3: every box the arrow keys reach is on screen", async ({ app, page }) => {
  app.files = wide(2, 12)
  await graph(app, page, `${PROJECT}?open=g0`)
  const view = (await page.getByTestId("graph").first().boundingBox())!
  await page.mouse.move(view.x + view.width / 2, view.y + view.height / 2)
  for (let i = 0; i < 4; i++) await page.mouse.wheel(0, -200)
  // A wheel turn is not waited for; together they reach the largest zoom.
  await still(page, () => expect.poll(async () => (await looking(page)).zoom).toBeCloseTo(2, 3))
  await page.locator('[data-phase="G0P0"]').focus()
  const reached = new Set<string>()
  for (const key of ["ArrowRight", "ArrowRight", "ArrowRight", "ArrowDown", "ArrowDown", "ArrowDown", "ArrowLeft", "ArrowUp"]) {
    await page.keyboard.press(key)
    // Where the key asks for a move, its target is the box with the focus on screen.
    await still(page, () => expect.poll(() => focusSeen(page)).toBe(true))
    reached.add(await page.evaluate(() => document.activeElement!.getAttribute("data-box")!))
    expect(await focusSeen(page)).toBe(true)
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
  await expect(page.getByTestId("phase-node")).toHaveCount(5)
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
  // Without groups there is no box, only the line of what is not sorted.
  await step("project without groups", '[data-project="harbour"] a', '[data-testid="unsorted"]')
  await step("list without groups", '[data-testid="unsorted"]', '[data-testid="item-row"]')
  console.log("steps with 6000 items, ms:", JSON.stringify(times))
  expect(Object.entries(times).filter(([, ms]) => ms >= 1500)).toEqual([])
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
