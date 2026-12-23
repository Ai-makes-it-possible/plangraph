// What the graph shows and does while pictures are laid out, kept and changed.
import type { Page } from "@playwright/test"
import { item, plan, type FixtureItem } from "./support/fixtures.ts"
import { painted, still } from "./support/painted.ts"
import { expect, test, type App } from "./support/test.ts"

const PROJECT = "#/project/harbour"
const phone = (page: Page) => (page.viewportSize()?.width ?? 0) < 640
const READABLE = 12 / 14 - 0.001

/** Groups whose phases depend on one another in a row, so that each open group needs the worker. */
function chained(ids: string[], phases: number, each = 1) {
  const items = ids.flatMap((_, g) =>
    Array.from({ length: phases }, (_, p) =>
      Array.from({ length: each }, (_, i) =>
        item("harbour", `G${g}P${p}-${i}`, "open", `G${g}P${p}`, i ? [`G${g}P${p}-${i - 1}`] : p ? [`G${g}P${p - 1}-0`] : []),
      ),
    ).flat(),
  )
  const table = {
    schema: 1,
    groups: ids.map((id, g) => ({ id, name: `Group number ${g}`, order: g + 1 })),
    phases: ids.flatMap((group, g) => Array.from({ length: phases }, (_, p) => ({ project: "harbour", phase: `G${g}P${p}`, group }))),
  }
  return { "plan.json": plan(items), "groups.json": table }
}

interface Seen {
  layouts: string[]
  hold: boolean
  held: (() => void)[]
}

/** Notes the first box of every layout that goes to the worker, and holds them back on demand. */
const watchWorker = (page: Page) =>
  page.addInitScript(() => {
    const seen: Seen = { layouts: [], hold: false, held: [] }
    Object.assign(window, { seen })
    const post = Worker.prototype.postMessage as (this: Worker, ...args: unknown[]) => void
    Worker.prototype.postMessage = function (this: Worker, ...args: unknown[]) {
      const message = args[0] as { cmd?: string; graph?: { children: { id: string }[] } }
      if (message.cmd === "layout") {
        seen.layouts.push(message.graph!.children[0]!.id)
        if (seen.hold) return void seen.held.push(() => post.apply(this, args))
      }
      post.apply(this, args)
    }
  })

const seen = <T>(page: Page, read: (seen: Seen) => T) => page.evaluate(`(${read})(window.seen)`) as Promise<T>
const hold = (page: Page) => seen(page, (s) => void (s.hold = true))
const release = (page: Page) =>
  seen(page, (s) => {
    s.hold = false
    for (const send of s.held.splice(0)) send()
  })

const go = (page: Page, hash: string) => page.evaluate((hash) => void (location.hash = hash), hash)

async function graph(app: App, page: Page, hash = PROJECT) {
  await app.open(hash)
  if (phone(page)) await page.getByRole("button", { name: "Show graph" }).click()
  await painted(page)
}

const zoomOf = (page: Page) =>
  page.evaluate(() => new DOMMatrix(getComputedStyle(document.querySelector('[data-testid="graph"] .react-flow__viewport')!).transform).a)

test("an overtaken picture starts the layout of no further group", async ({ app, page }) => {
  app.files = chained(["g0", "g1", "g2"], 4)
  await watchWorker(page)
  await graph(app, page)
  await hold(page)
  await go(page, `${PROJECT}?open=g0,g1`)
  await expect.poll(() => seen(page, (s) => s.held.length)).toBe(1)
  await go(page, `${PROJECT}?open=g2`)
  await expect(page).toHaveURL(/open=g2$/)
  await release(page)
  await painted(page)
  await expect(page.getByTestId("phase-node")).toHaveCount(4)
  expect(await seen(page, (s) => s.layouts.filter((id) => id.startsWith("p:G1")))).toEqual([])
})

test("the closed picture needs no worker, also while the worker does not arrive", async ({ app, page }) => {
  app.files = chained(["g0", "g1", "g2"], 4)
  let arrive!: () => void
  const held = new Promise<void>((done) => (arrive = done))
  await page.route("**/elk-worker*", async (route) => {
    await held
    await route.continue()
  })
  await app.open(PROJECT)
  if (phone(page)) await page.getByRole("button", { name: "Show graph" }).click()
  await expect(page.getByTestId("group-node")).toHaveCount(3, { timeout: 4000 })
  // Also after a picture that waits for the worker was asked for.
  await app.open(`${PROJECT}?open=g1`)
  await page.reload()
  if (phone(page)) await page.getByRole("button", { name: "Show graph" }).click()
  await page.getByRole("button", { name: "Close all" }).click()
  await expect(page.getByTestId("group-node")).toHaveCount(3, { timeout: 4000 })
  arrive()
  await painted(page)
})

test("the helper waits for the picture of the present address", async ({ app, page }) => {
  app.files = chained(["g0", "g1"], 3)
  await graph(app, page)
  // The address has changed, and the page hears of it half a second later.
  await page.evaluate((hash) => {
    history.replaceState(null, "", hash)
    setTimeout(() => dispatchEvent(new HashChangeEvent("hashchange")), 500)
  }, `${PROJECT}?phase=G0P0`)
  await painted(page)
  expect(await page.getByTestId("phase-node").count()).toBe(3)
})

test("of groups opened before either is painted, the last one is shown readably", async ({ app, page }) => {
  app.files = chained(["g,0", "g1", "g2", "g3"], 30)
  await watchWorker(page)
  await graph(app, page)
  await hold(page)
  await page.locator('[data-box="g:g1"]').dispatchEvent("click")
  await expect(page).toHaveURL(/open=g1$/)
  await page.locator('[data-box="g:g,0"]').dispatchEvent("click")
  await expect(page).toHaveURL(/open=g1,g%2C0$/)
  await release(page)
  await painted(page)
  await still(page)
  expect(await zoomOf(page)).toBeGreaterThanOrEqual(READABLE)
  const name = (id: string) => page.locator(`[data-testid="group-area"][data-group="${id}"] [data-testid="group-name"]`)
  await expect(name("g,0")).toBeInViewport()

  // A copied address does the same with the group it names last.
  await app.open(`${PROJECT}?open=g2,g%2C0,g1`)
  await page.reload()
  if (phone(page)) await page.getByRole("button", { name: "Show graph" }).click()
  await painted(page)
  await still(page)
  expect(await zoomOf(page)).toBeGreaterThanOrEqual(READABLE)
  await expect(name("g1")).toBeInViewport()
})

test("a new order of the same groups during the layout moves the camera to the group named last", async ({ app, page }) => {
  app.files = chained(["g0", "g1"], 30)
  await watchWorker(page)
  await graph(app, page)
  await hold(page)
  await go(page, `${PROJECT}?open=g0,g1`)
  await expect.poll(() => seen(page, (s) => s.held.length)).toBe(1)
  await go(page, `${PROJECT}?open=g1,g0`)
  await release(page)
  await painted(page)
  await still(page)
  expect(await zoomOf(page)).toBeGreaterThanOrEqual(READABLE)
  // The group named last starts inside the view; a part of a neighbour may show beside it.
  const view = (await page.getByTestId("graph").first().boundingBox())!
  const area = (await page.locator('[data-testid="group-area"][data-group="g0"]').boundingBox())!
  expect(area.x).toBeGreaterThanOrEqual(view.x - 1)
  expect(area.x).toBeLessThan(view.x + view.width / 2)
})

test("closing the panel with the keyboard brings the phase into view, no further than needed", async ({ app, page }) => {
  app.files = chained(["g0", "g1"], 4)
  await graph(app, page, `${PROJECT}?open=g0`)
  const phase = page.locator('[data-testid="phase-node"][data-phase="G0P0"]')
  await phase.focus()
  await page.keyboard.press("Enter")
  await expect(page.getByTestId("panel")).toBeVisible()
  await still(page)
  if (!phone(page)) {
    const view = (await page.getByTestId("graph").first().boundingBox())!
    for (let i = 0; i < 3; i++) {
      // Above the link of the graph library in the lower corner.
      await page.mouse.move(view.x + view.width - 6, view.y + view.height - 60)
      await page.mouse.down()
      await page.mouse.move(view.x + 6, view.y + 6, { steps: 5 })
      await page.mouse.up()
    }
    await expect(phase).not.toBeInViewport()
  }
  await page.getByRole("button", { name: "Close the phase" }).focus()
  await page.keyboard.press("Enter")
  await expect(page.getByTestId("panel")).toHaveCount(0)
  await expect(phase).toBeFocused()
  await still(page)
  const gaps = await phase.evaluate((el) => {
    const view = document.querySelector('[data-testid="graph"]')!.getBoundingClientRect()
    const r = el.getBoundingClientRect()
    return [r.left - view.left, r.top - view.top, view.right - r.right, view.bottom - r.bottom]
  })
  expect(Math.min(...gaps)).toBeGreaterThanOrEqual(-1)
  if (!phone(page)) expect(Math.min(...gaps)).toBeLessThan(48)
})

test("a drag takes over from a move that has not ended", async ({ app, page }) => {
  test.skip(phone(page), "one pointer is enough to tell")
  app.files = chained(["g0", "g1"], 4)
  await graph(app, page, `${PROJECT}?open=g0`)
  await still(page)
  const view = (await page.getByTestId("graph").first().boundingBox())!
  /** Where a box lies from the middle of the graph. */
  const offset = () =>
    page.locator('[data-testid="phase-node"][data-phase="G0P0"]').evaluate((el) => {
      const view = document.querySelector('[data-testid="graph"]')!.getBoundingClientRect()
      const r = el.getBoundingClientRect()
      return { x: r.x - view.x - view.width / 2, y: r.y - view.y - view.height / 2 }
    })
  // The button starts a move, and the drag follows before its time is up.
  await page.getByRole("button", { name: "Fit the graph" }).click()
  await page.mouse.move(view.x + 6, view.y + view.height - 6)
  await page.mouse.down()
  await page.mouse.move(view.x + 206, view.y + view.height - 106)
  await page.mouse.up()
  const dragged = await offset()
  const size = page.viewportSize()!
  await page.setViewportSize({ width: size.width - 120, height: size.height - 80 })
  await still(page)
  const after = await offset()
  expect(Math.abs(after.x - dragged.x)).toBeLessThan(2)
  expect(Math.abs(after.y - dragged.y)).toBeLessThan(2)
})

test("the box of the unsorted opens itself, also where a phase of its old name stands for another", async ({ app, page }) => {
  app.files = {
    "plan.json": plan([item("harbour", "STORE-1", "open", "STORE"), item("harbour", "UNSURE-1", "open", "STORE")]),
    "groups.json": {
      schema: 1,
      groups: [{ id: "data", name: "Data" }],
      phases: [{ project: "harbour", phase: "STORE", group: "data" }, { project: "harbour", phase: "to be placed", same_as: "STORE" }],
      items: [{ key: "harbour:UNSURE-1", phase: "STORE", shown: "not-sorted-yet" }],
    },
  }
  await app.open(`${PROJECT}?open=other`)
  if (!phone(page)) await painted(page)
  await page.getByRole("button", { name: /to be placed/ }).click()
  const panel = page.getByTestId("panel")
  await expect(panel.getByRole("heading", { level: 2 })).toHaveText("to be placed")
  await expect(panel.getByTestId("item-row")).toContainText(["UNSURE-1"])
  await expect(page.getByTestId("path")).toContainText("Not sorted yet›to be placed")
  await page.reload()
  await expect(panel.getByRole("heading", { level: 2 })).toHaveText("to be placed")
  await expect(page).toHaveTitle(/^to be placed/)
})

test("with all links, a group of more than 40 phases shows its arrows as simple curves", async ({ app, page }) => {
  app.files = chained(["g0", "g1"], 45)
  await graph(app, page, `${PROJECT}?open=g0`)
  const inner = page.locator('[data-testid="link"][data-source^="p:"][data-target^="p:"]')
  await expect(inner).toHaveCount(0)
  await page.getByRole("switch", { name: "Show all links" }).click()
  await expect(inner).toHaveCount(44)
  const paths = await inner.locator("path.react-flow__edge-path").evaluateAll((all) => all.map((p) => p.getAttribute("d")!))
  expect(paths.filter((d) => !/^M[^MQLC]+Q[^MQLC]+$/.test(d))).toEqual([])
  await page.getByRole("switch", { name: "Show all links" }).click()
  await expect(inner).toHaveCount(0)
})

test("phases whose item keys read the same when joined keep their own graphs", async ({ app, page }) => {
  const keyed = (track: string, key: string, priority: number): FixtureItem => item("harbour", key.slice(8), "open", track, [], { key, priority })
  const items = [
    keyed("ONE", "harbour:a harbour:b", 5),
    keyed("ONE", "harbour:c", 3),
    keyed("TWO", "harbour:a", 5),
    keyed("TWO", "harbour:b harbour:c", 3),
  ]
  app.files = { "plan.json": plan(items), "groups.json": { schema: 1, groups: [] } }
  const panel = page.getByTestId("panel")
  await app.open(`${PROJECT}?phase=ONE&view=graph`)
  await expect(panel.getByTestId("item-node")).toHaveCount(2)
  await go(page, `${PROJECT}?phase=TWO&view=graph`)
  await expect(panel.getByRole("heading", { name: "TWO" })).toBeVisible()
  await expect(panel.locator('[data-testid="item-node"][data-key="harbour:a"]')).toBeInViewport()
  await expect(panel.locator('[data-testid="item-node"][data-key="harbour:b harbour:c"]')).toBeInViewport()
  const [one, two] = await Promise.all((await panel.getByTestId("item-node").all()).map((n) => n.boundingBox()))
  expect(Math.abs(one!.x - two!.x) + Math.abs(one!.y - two!.y)).toBeGreaterThan(20)
})

test("only the last pictures are kept: the first of 22 is laid out again", async ({ app, page }) => {
  test.skip(page.viewportSize()!.width < 1280, "one screen is enough")
  test.setTimeout(90_000)
  const ids = Array.from({ length: 22 }, (_, g) => `g${g}`)
  app.files = chained(ids, 2, 2)
  await watchWorker(page)
  await graph(app, page)
  const scenes = () => seen(page, (s) => s.layouts.filter((id) => id === "p:G0P0").length)
  const graphs = () => seen(page, (s) => s.layouts.filter((id) => id.startsWith("harbour:G0P0")).length)
  const visit = async (g: number) => {
    await go(page, `${PROJECT}?open=g${g}`)
    await painted(page)
    await go(page, `${PROJECT}?open=g${g}&phase=G${g}P0&view=graph`)
    await expect(page.getByTestId("panel").locator(`[data-testid="item-node"][data-key="harbour:G${g}P0-0"]`)).toBeVisible()
  }
  for (let g = 0; g < ids.length; g++) await visit(g)
  expect([await scenes(), await graphs()]).toEqual([1, 1])
  await visit(0)
  expect([await scenes(), await graphs()]).toEqual([2, 2])
})

/** The phases of one group that are faded. */
const faded = (page: Page, group: number) => page.locator(`.box-dim [data-box^="p:G${group}P"]`)

test("a box that slides under a resting pointer does not fade the group just opened", async ({ app, page }) => {
  test.skip(phone(page), "a finger does not rest over the page")
  app.files = chained(["g0", "g1", "g2", "g3", "g4", "g5"], 3)
  // Which of the two brings another box under the pointer depends on the size of the window.
  for (const group of [2, 3]) {
    await page.goto("about:blank")
    await graph(app, page, `${PROJECT}?open=g0`)
    await page.waitForTimeout(350)
    const card = (await page.locator(`[data-box="g:g${group}"]`).boundingBox())!
    const size = page.viewportSize()!
    await page.mouse.click(Math.min(size.width - 10, card.x + card.width / 2), Math.min(size.height - 10, card.y + card.height / 2))
    await painted(page)
    await expect(page.locator(`[data-testid="phase-node"][data-phase^="G${group}P"]`)).toHaveCount(3)
    await page.waitForTimeout(600)
    await expect(faded(page, group)).toHaveCount(0)
  }
})

test("a group opened by keyboard keeps its own boxes clear", async ({ app, page }) => {
  app.files = chained(["g0", "g1", "g2", "g3", "g4", "g5"], 3)
  await graph(app, page, `${PROJECT}?open=g0`)
  await page.locator('[data-box="g:g2"]').focus()
  await page.keyboard.press("Enter")
  await painted(page)
  await expect(page.locator('[data-testid="phase-node"][data-phase^="G2P"]')).toHaveCount(3)
  await expect(page.locator('[data-box="g:g2"]')).toBeFocused()
  await page.waitForTimeout(600)
  await expect(faded(page, 2)).toHaveCount(0)
})

/** Puts the mouse on the part of a box that is inside the graph. */
async function pointAt(page: Page, box: string) {
  const view = (await page.getByTestId("graph").boundingBox())!
  const r = (await page.locator(`[data-box="${box}"]`).boundingBox())!
  const middle = (from: number, to: number) => (from + to) / 2
  await page.mouse.move(
    middle(Math.max(r.x, view.x), Math.min(r.x + r.width, view.x + view.width)),
    middle(Math.max(r.y, view.y), Math.min(r.y + r.height, view.y + view.height)),
  )
}

test("Back to the graph under a resting mouse fades nothing", async ({ app, page }) => {
  test.skip(phone(page), "a finger does not rest over the page")
  app.files = chained(["g0", "g1"], 3)
  await graph(app, page, `${PROJECT}?open=g0`)
  await page.waitForTimeout(350)
  await pointAt(page, "p:G0P0")
  await expect(page.locator(".box-dim")).not.toHaveCount(0)
  await go(page, "#/now")
  await expect(page.getByTestId("graph")).toHaveCount(0)
  await page.goBack()
  await painted(page)
  await page.waitForTimeout(600)
  await expect(page.locator(".box-dim")).toHaveCount(0)
})

test("the keyboard focus ends the hover of a resting mouse", async ({ app, page }) => {
  test.skip(phone(page), "a finger does not rest over the page")
  app.files = chained(["g0", "g1", "g2"], 3)
  await graph(app, page, `${PROJECT}?open=g0`)
  await page.waitForTimeout(350)
  await pointAt(page, "g:g1")
  await expect(faded(page, 0)).toHaveCount(3)
  const header = page.locator('[data-box="g:g0"]')
  await header.focus()
  await page.keyboard.press("Shift+Tab")
  await page.keyboard.press("Tab")
  await expect(header).toBeFocused()
  await page.waitForTimeout(600)
  await expect(faded(page, 0)).toHaveCount(0)
})

test("a key ends the hover of a resting mouse, and coming back picks the box again", async ({ app, page }) => {
  test.skip(phone(page), "a finger does not rest over the page")
  app.files = chained(["g0", "g1", "g2"], 3)
  await graph(app, page)
  const header = page.locator('[data-box="g:g0"]')
  await header.click()
  await painted(page)
  await page.waitForTimeout(350)
  await expect(header).toBeFocused()
  await pointAt(page, "g:g1")
  await expect(faded(page, 0)).toHaveCount(3)
  // Nothing lies above: the focus stays where it is and only its ring appears.
  await page.keyboard.press("ArrowUp")
  await expect(header).toBeFocused()
  await expect(faded(page, 0)).toHaveCount(0)
  // Out of the graph and back to the very same point.
  await page.mouse.move(2, 2)
  await pointAt(page, "g:g1")
  await expect(faded(page, 0)).toHaveCount(3)
  // Tab from the button before the graph: the key is pressed outside it, the focus arrives inside.
  await page.getByRole("button", { name: "Close all" }).focus()
  await page.keyboard.press("Tab")
  await expect(header).toBeFocused()
  await expect(faded(page, 0)).toHaveCount(0)
})
