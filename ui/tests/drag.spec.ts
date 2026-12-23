// What the reader's own hand does to a move of the graph.
import type { Page } from "@playwright/test"
import { chained, item, plan } from "./support/fixtures.ts"
import { moving, painted, still, viewOf } from "./support/painted.ts"
import { expect, test, type App } from "./support/test.ts"

test.skip(({ viewport }) => viewport!.width < 640, "one pointer is enough to tell")

test("a drag takes over from a move that has not ended", async ({ app, page }) => {
  app.files = chained(["g0", "g1"], 4)
  await app.open("#/project/harbour?open=g0")
  await still(page, () => painted(page))
  const view = (await page.getByTestId("graph").first().boundingBox())!
  /** Drags the ground of the graph up and to the right. */
  const drag = async () => {
    await page.mouse.move(view.x + 6, view.y + view.height - 6)
    await page.mouse.down()
    await page.mouse.move(view.x + 206, view.y + view.height - 106)
    await page.mouse.up()
  }
  /** Where a box lies from the middle of the graph. */
  const offset = () =>
    page.locator('[data-testid="phase-node"][data-phase="G0P0"]').evaluate((el) => {
      const view = document.querySelector('[data-testid="graph"]')!.getBoundingClientRect()
      const r = el.getBoundingClientRect()
      return { x: r.x - view.x - view.width / 2, y: r.y - view.y - view.height / 2 }
    })
  // The page and its animations read the time here. It stands still until the test lets it pass,
  // so a move ends no sooner on a slow machine than on a fast one.
  await page.evaluate(() => {
    let now = performance.now()
    performance.now = () => now
    Object.assign(window, { pass: (ms: number) => void (now += ms) })
  })
  const clock = () => page.evaluate(() => performance.now())
  // Away from where Fit leads, so that its move is one to see.
  await drag()
  const clicked = await clock()
  const unfitted = await viewOf(page)
  // The button starts a move, and the drag follows when less than half its time has passed.
  await page.getByRole("button", { name: "Fit the graph" }).click()
  await page.evaluate(() => (window as unknown as { pass(ms: number): void }).pass(100))
  await expect.poll(() => viewOf(page)).not.toBe(unfitted)
  await drag()
  const dragged = await offset()
  const size = page.viewportSize()!
  const unsized = await viewOf(page)
  await page.setViewportSize({ width: size.width - 120, height: size.height - 80 })
  await still(page, () => expect.poll(() => viewOf(page)).not.toBe(unsized))
  // The new size has reached the page inside the 220 ms of the move.
  expect((await clock()) - clicked).toBeLessThan(220)
  const after = await offset()
  expect(Math.abs(after.x - dragged.x)).toBeLessThan(2)
  expect(Math.abs(after.y - dragged.y)).toBeLessThan(2)
})

/** A group of two linked unfinished phases and so many finished ones that, opened, they reach below the view. */
function manyFinished() {
  const done = Array.from({ length: 20 }, (_, i) => `F${i}`)
  const items = [
    item("harbour", "U-1", "open", "U"),
    item("harbour", "V-1", "open", "V", ["U-1"]),
    item("harbour", "NEXT-1", "open", "NEXT", ["U-1"]),
    ...done.map((phase) => item("harbour", `${phase}-1`, "done", phase)),
  ]
  const phases = [...["U", "V", ...done].map((phase) => ({ project: "harbour", phase, group: "g" })), { project: "harbour", phase: "NEXT", group: "h" }]
  return {
    "plan.json": plan(items),
    "groups.json": { schema: 1, groups: [{ id: "g", name: "G" }, { id: "h", name: "H" }], phases },
  }
}

const fold = (page: Page) => page.getByTestId("finished-fold")
/** Where the line of the finished phases lies on the screen, once the view is at rest. */
async function place(page: Page, reached: () => Promise<unknown> = () => painted(page)) {
  await still(page, reached)
  const { x, y } = (await fold(page).boundingBox())!
  return { x: Math.round(x), y: Math.round(y) }
}

async function openGroup(app: App, page: Page) {
  app.files = manyFinished()
  // The page's layouts wait while `holding` is set.
  await page.addInitScript(() => {
    const post = Worker.prototype.postMessage
    const held: (() => void)[] = []
    let holding = false
    Worker.prototype.postMessage = function (this: Worker, message: unknown) {
      if (holding) held.push(() => post.call(this, message))
      else post.call(this, message)
    }
    Object.assign(window, {
      hold: () => void (holding = true),
      release: () => {
        holding = false
        held.splice(0).forEach((send) => send())
      },
    })
  })
  await app.open("#/project/harbour?open=g")
  return place(page)
}

test("G4: the reader's click on the finished phases moves the view up to them", async ({ app, page }) => {
  const before = await openGroup(app, page)
  await fold(page).click()
  expect((await place(page)).y).toBeLessThan(before.y - 100)
})

/** Drags the ground of the graph up and to the right. */
async function nudge(page: Page) {
  const view = (await page.getByTestId("graph").boundingBox())!
  await page.mouse.move(view.x + 6, view.y + view.height - 6)
  await page.mouse.down()
  await page.mouse.move(view.x + 46, view.y + view.height - 46)
  await page.mouse.up()
}

const HANDS: [string, (page: Page) => Promise<unknown>][] = [
  ["a drag", nudge],
  [
    "the wheel",
    async (page) => {
      const view = (await page.getByTestId("graph").boundingBox())!
      await page.mouse.move(view.x + 6, view.y + view.height - 6)
      await page.mouse.wheel(0, 40)
    },
  ],
  ["a key", (page) => page.keyboard.press("Shift")],
  [
    "Fit",
    async (page) => {
      const left = await moving(page)
      await page.getByRole("button", { name: "Fit the graph" }).click()
      await left()
    },
  ],
]

for (const [hand, act] of HANDS) {
  test(`G4: ${hand} while the opened phases are laid out keeps the view`, async ({ app, page }) => {
    await openGroup(app, page)
    // In a window of another size the open group is laid out anew, so this click waits for the worker.
    const { width, height } = page.viewportSize()!
    await page.setViewportSize({ width: width - 60, height })
    await place(page)
    // Away from where Fit leads, so that its move is one to see.
    await nudge(page)
    await place(page)
    await page.evaluate(() => (window as unknown as { hold(): void }).hold())
    await fold(page).click()
    await expect(page.getByTestId("graph")).toHaveAttribute("data-pending", "true")
    await act(page)
    const held = await place(page, async () => {})
    await page.evaluate(() => (window as unknown as { release(): void }).release())
    await expect(fold(page)).toHaveAttribute("aria-expanded", "true")
    expect(await place(page)).toEqual(held)
  })
}

test("G4: an address and Back open the finished phases without moving the view", async ({ app, page }) => {
  const before = await openGroup(app, page)
  await page.evaluate(() => void (location.hash += "&done=g"))
  await expect(fold(page)).toHaveAttribute("aria-expanded", "true")
  expect(await place(page)).toEqual(before)
  await page.goBack()
  await expect(fold(page)).toHaveAttribute("aria-expanded", "false")
  const closed = await place(page)
  await page.goForward()
  await expect(fold(page)).toHaveAttribute("aria-expanded", "true")
  expect(await place(page)).toEqual(closed)
})
