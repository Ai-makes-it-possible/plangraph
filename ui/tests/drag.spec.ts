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
/** Where the line of the finished phases, or another box, lies on the screen, once the view is at rest. */
async function place(page: Page, reached: () => Promise<unknown> = () => painted(page), box = fold(page)) {
  await still(page, reached)
  const { x, y } = (await box.boundingBox())!
  return { x: Math.round(x), y: Math.round(y) }
}

async function load(app: App, page: Page, hash: string) {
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
  await app.open(hash)
  await painted(page)
}

async function openGroup(app: App, page: Page) {
  await load(app, page, "#/project/harbour?open=g")
  return place(page)
}

test("G4: the reader's click on the finished phases moves the view up to them", async ({ app, page }) => {
  const before = await openGroup(app, page)
  await fold(page).click()
  expect((await place(page)).y).toBeLessThan(before.y - 100)
})

/** Drags the ground of the graph up and to the right. */
async function nudge(page: Page, up = 40) {
  const view = (await page.getByTestId("graph").boundingBox())!
  await page.mouse.move(view.x + 6, view.y + view.height - 6)
  await page.mouse.down()
  await page.mouse.move(view.x + 46, view.y + view.height - 6 - up)
  await page.mouse.up()
}

const card = (page: Page, phase: string) => page.locator(`[data-testid="phase-node"][data-phase="${phase}"]`)

/**
 * The open group, laid out for a window of another size than the present one, so that the next step
 * in it waits for the worker, which is held. The cards above the fold lie partly above the view.
 */
async function held(app: App, page: Page) {
  await openGroup(app, page)
  const { width, height } = page.viewportSize()!
  await page.setViewportSize({ width: width - 60, height })
  await place(page)
  const graph = (await page.getByTestId("graph").boundingBox())!
  await nudge(page, (await card(page, "V").boundingBox())!.y - graph.y + 40)
  await place(page)
  await page.evaluate(() => (window as unknown as { hold(): void }).hold())
}
const release = (page: Page) => page.evaluate(() => (window as unknown as { release(): void }).release())
const pending = (page: Page) => expect(page.getByTestId("graph")).toHaveAttribute("data-pending", "true")

/** Whether the card of a phase lies wholly in the graph. */
const inView = (page: Page, phase: string) =>
  card(page, phase).evaluate((el) => {
    const view = document.querySelector('[data-testid="graph"]')!.getBoundingClientRect()
    const r = el.getBoundingClientRect()
    return r.left >= view.left - 1 && r.right <= view.right + 1 && r.top >= view.top - 1 && r.bottom <= view.bottom + 1
  })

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
  [
    "a key that moves the focus to a card out of view",
    async (page) => {
      const left = await moving(page)
      await page.keyboard.press("Shift+Tab")
      await left()
    },
  ],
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
    await held(app, page)
    await fold(page).click()
    await pending(page)
    await act(page)
    const left = await place(page, async () => {})
    await release(page)
    await expect(fold(page)).toHaveAttribute("aria-expanded", "true")
    expect(await place(page)).toEqual(left)
  })
}

test("G4: a key that moves nothing keeps the move to the opened phases", async ({ app, page }) => {
  await held(app, page)
  await fold(page).click()
  await pending(page)
  await page.keyboard.press("Shift")
  const left = await place(page, async () => {})
  await release(page)
  await expect(fold(page)).toHaveAttribute("aria-expanded", "true")
  expect((await place(page)).y).toBeLessThan(left.y - 50)
})

/** Chooses an item of a finished phase by the search. */
async function search(page: Page) {
  await page.getByRole("combobox").fill("f9 1 task")
  await page.getByRole("option").first().click()
}

const CHOICES: [string, (page: Page) => Promise<unknown>][] = [
  ["the search", search],
  ["an address", (page) => page.evaluate(() => void (location.hash = "#/project/harbour?open=g&phase=F9&item=F9-1"))],
]

for (const [way, choose] of CHOICES) {
  test(`G4: an item of a finished phase chosen by ${way} comes into view once its card is laid out`, async ({ app, page }) => {
    await held(app, page)
    await choose(page)
    await pending(page)
    await expect(card(page, "F9")).toHaveCount(0)
    await release(page)
    await still(page, () => painted(page))
    expect(await inView(page, "F9")).toBe(true)
  })

  test(`G4: a drag while the card chosen by ${way} is laid out keeps the view`, async ({ app, page }) => {
    await held(app, page)
    await choose(page)
    await pending(page)
    await place(page, async () => {})
    await nudge(page)
    const left = await place(page, async () => {})
    await release(page)
    await expect(fold(page)).toHaveAttribute("aria-expanded", "true")
    expect(await place(page)).toEqual(left)
  })
}

test("G4: a drag while a closed group is laid out for a chosen item keeps the view", async ({ app, page }) => {
  await load(app, page, "#/project/harbour")
  const group = page.locator('.react-flow__node[data-id="g:g"]')
  await place(page, () => painted(page), group)
  await page.evaluate(() => (window as unknown as { hold(): void }).hold())
  await search(page)
  await pending(page)
  await place(page, async () => {}, group)
  await nudge(page)
  const left = await place(page, async () => {}, group)
  await release(page)
  await expect(card(page, "F9")).toHaveCount(1)
  expect(await place(page, () => painted(page), group)).toEqual(left)
})

test("G4: Back while a chosen card is laid out leaves the view to the reader", async ({ app, page }) => {
  await held(app, page)
  await fold(page).click()
  await pending(page)
  await search(page)
  await expect(page).toHaveURL(/item=F9-1$/)
  await page.goBack()
  await expect(page).toHaveURL(/open=g&done=g$/)
  const left = await place(page, async () => {})
  await release(page)
  await expect(fold(page)).toHaveAttribute("aria-expanded", "true")
  expect(await place(page)).toEqual(left)
})

test("G4: an address and Back open the finished phases without moving the view", async ({ app, page }) => {
  const before = await openGroup(app, page)
  await page.evaluate(() => void (location.hash += "&done=g"))
  await expect(fold(page)).toHaveAttribute("aria-expanded", "true")
  expect(await place(page)).toEqual(before)
  await fold(page).click()
  await expect(fold(page)).toHaveAttribute("aria-expanded", "false")
  const closed = await place(page)
  await page.goBack()
  await expect(fold(page)).toHaveAttribute("aria-expanded", "true")
  expect(await place(page)).toEqual(closed)
})
