// What the reader's own hand does to a move of the graph.
import type { Locator, Page } from "@playwright/test"
import { chained, item, plan } from "./support/fixtures.ts"
import { endGraphDrag } from "./support/graph-drag.ts"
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
    await endGraphDrag(page)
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

/** A group far taller than the view once it is open, and group `h` below it: the fourth of three columns. */
function tallAbove() {
  const many = Array.from({ length: 36 }, (_, i) => `F${i}`)
  const groups = ["g", "a", "b", "h", "c", "d", "e"]
  const places: [string, string][] = [
    ...many.map((phase): [string, string] => [phase, "g"]),
    ["NEXT", "h"],
    ["LAST", "h"],
    ...["a", "b", "c", "d", "e"].map((id): [string, string] => [id.toUpperCase(), id]),
  ]
  // A link in each of the two groups, so that their layout takes the worker.
  const after: Record<string, string> = { F1: "F0-1", LAST: "NEXT-1" }
  const items = places.map(([phase]) => item("harbour", `${phase}-1`, "open", phase, after[phase] ? [after[phase]] : []))
  return {
    "plan.json": plan([...items, item("harbour", "NEXT-2", "open", "NEXT")]),
    "groups.json": {
      schema: 1,
      groups: groups.map((id, order) => ({ id, name: id.toUpperCase(), order })),
      phases: places.map(([phase, group]) => ({ project: "harbour", phase, group })),
    },
  }
}

const fold = (page: Page) => page.getByTestId("finished-fold")
/** Where the line of the finished phases, or another box, lies on the screen, once the view is at rest. */
async function place(page: Page, reached: () => Promise<unknown> = () => painted(page), box = fold(page)) {
  await still(page, reached)
  const { x, y } = (await box.boundingBox())!
  return { x: Math.round(x), y: Math.round(y) }
}

async function load(app: App, page: Page, hash: string, files: App["files"] = manyFinished()) {
  app.files = files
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
async function nudge(page: Page, up = 40, right = 40) {
  const view = (await page.getByTestId("graph").boundingBox())!
  await page.mouse.move(view.x + 6, view.y + view.height - 6)
  await page.mouse.down()
  await page.mouse.move(view.x + 6 + right, view.y + view.height - 6 - up)
  await endGraphDrag(page)
}

const card = (page: Page, phase: string) => page.locator(`[data-testid="phase-node"][data-phase="${phase}"]`)

/**
 * The open group, laid out for a window of another size than the present one, so that the next step
 * in it waits for the worker, which is held. The cards above the fold lie partly above the view.
 */
async function held(app: App, page: Page) {
  await openGroup(app, page)
  await resize(page)
  await place(page)
  const graph = (await page.getByTestId("graph").boundingBox())!
  await nudge(page, (await card(page, "V").boundingBox())!.y - graph.y + 40)
  await place(page)
  await hold(page)
}
/** Gives the window another size, so that no picture laid out before fits the next step. */
async function resize(page: Page) {
  const { width, height } = page.viewportSize()!
  await page.setViewportSize({ width: width - 60, height })
}
const hold = (page: Page) => page.evaluate(() => (window as unknown as { hold(): void }).hold())
const release = (page: Page) => page.evaluate(() => (window as unknown as { release(): void }).release())
const pending = (page: Page) => expect(page.getByTestId("graph")).toHaveAttribute("data-pending", "true")

/** Whether a box lies wholly in the graph. */
const inView = (box: Locator) =>
  box.evaluate((el) => {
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

const comesIntoView =
  (choose: (page: Page) => Promise<unknown>) =>
  async ({ app, page }: { app: App; page: Page }) => {
    await held(app, page)
    await choose(page)
    await pending(page)
    await expect(card(page, "F9")).toHaveCount(0)
    await release(page)
    await still(page, () => painted(page))
    expect(await inView(card(page, "F9"))).toBe(true)
  }

for (const [way, choose] of CHOICES) {
  test(`G4: an item of a finished phase chosen by ${way} comes into view once its card is laid out`, comesIntoView(choose))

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
  await hold(page)
  await search(page)
  await pending(page)
  await place(page, async () => {}, group)
  await nudge(page)
  const left = await place(page, async () => {}, group)
  await release(page)
  await expect(card(page, "F9")).toHaveCount(1)
  expect(await place(page, () => painted(page), group)).toEqual(left)
})

async function backLeavesTheView({ app, page }: { app: App; page: Page }) {
  await held(app, page)
  await fold(page).click()
  await pending(page)
  await search(page)
  await expect(page.getByTestId("panel")).toContainText("F9-1")
  await page.goBack()
  await expect(page.getByTestId("panel")).toHaveCount(0)
  const left = await place(page, async () => {})
  await release(page)
  await expect(fold(page)).toHaveAttribute("aria-expanded", "true")
  expect(await place(page)).toEqual(left)
}

test("G4: Back while a chosen card is laid out leaves the view to the reader", backLeavesTheView)

test.describe("without the Navigation API", () => {
  test.beforeEach(({ page }) => page.addInitScript(() => void Object.defineProperty(window, "navigation", { value: undefined })))
  for (const [way, choose] of CHOICES) test(`G4: an item chosen by ${way} comes into view`, comesIntoView(choose))
  test("G4: Back leaves the view to the reader", backLeavesTheView)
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

/** How many boxes of the project's graph lie at least in part inside it. */
const boxesInView = (page: Page) =>
  page
    .getByTestId("graph")
    .first()
    .evaluate((graph) => {
      const view = graph.getBoundingClientRect()
      return [...graph.querySelectorAll(".react-flow__node")].filter((node) => {
        const r = node.getBoundingClientRect()
        return r.right > view.left && r.left < view.right && r.bottom > view.top && r.top < view.bottom
      }).length
    })

const box = (page: Page, id: string) => page.locator(`.react-flow__node[data-id="${id}"]`).first()

test("G4: Back that closes a tall group above never leaves an empty canvas", async ({ app, page }) => {
  await load(app, page, "#/project/harbour?open=h&phase=NEXT", tallAbove())
  await page.evaluate(() => void (location.hash = "#/project/harbour?open=h,g&phase=F35"))
  await expect(card(page, "F35")).toHaveCount(1)
  await place(page, () => painted(page), card(page, "F35"))
  expect((await box(page, "g:h").boundingBox())!.y).toBeGreaterThan((await box(page, "g:g").boundingBox())!.y + 1000)
  await resize(page)
  await place(page, () => painted(page), card(page, "F35"))
  await hold(page)
  await page.goBack()
  await pending(page)
  await place(page, async () => {}, card(page, "NEXT"))
  await release(page)
  await expect(card(page, "F35")).toHaveCount(0)
  await still(page, () => painted(page))
  expect(await boxesInView(page)).toBeGreaterThan(0)
})

test("G4: folding the finished phases while the reader pans never leaves an empty canvas", async ({ app, page }) => {
  await load(app, page, "#/project/harbour?open=g&done=g")
  await resize(page)
  await place(page)
  await hold(page)
  await fold(page).click()
  await pending(page)
  const top = (await page.getByTestId("graph").boundingBox())!.y
  for (let left = 8; left && (await fold(page).boundingBox())!.y > top - 100; left--) await nudge(page, 300)
  expect((await fold(page).boundingBox())!.y).toBeLessThanOrEqual(top - 100)
  expect(await boxesInView(page)).toBeGreaterThan(0)
  await release(page)
  await expect(fold(page)).toHaveAttribute("aria-expanded", "false")
  await still(page, () => painted(page))
  expect(await boxesInView(page)).toBeGreaterThan(0)
})

/** Steps of the reader, each done once the page shows its sign. */
const opens = (group: string) => async (page: Page) => {
  await box(page, `g:${group}`).locator("[aria-expanded]").first().click()
  await expect(page.getByTestId("graph").first()).toHaveAttribute("data-address", new RegExp(`open=([^&]*,)?${group}(&|,|$)`))
}
const chooses = (words: string, id: string) => async (page: Page) => {
  await page.getByRole("combobox").fill(words)
  await page.getByRole("option").first().click()
  await expect(page.getByTestId("details")).toHaveAttribute("data-key", `harbour:${id}`)
}
/** Drags the chosen card out of the graph to the right. */
const pansAway = (phase: string) => async (page: Page) => {
  const right = async () => {
    const view = (await page.getByTestId("graph").first().boundingBox())!
    return view.x + view.width - (await card(page, phase).boundingBox())!.x
  }
  await nudge(page, 0, (await right()) + 10)
  await place(page, async () => {}, card(page, phase))
  expect(await right()).toBeLessThan(0)
}

const LATEST: {
  wish: string
  hash: string
  files?: () => App["files"]
  before?: (page: Page) => Promise<unknown>
  steps: ((page: Page) => Promise<unknown>)[]
  shown: (page: Page) => Locator
}[] = [
  {
    wish: "an item whose card is still to be laid out, chosen after a group is opened",
    hash: "?open=g",
    before: (page) => page.getByRole("button", { name: "Fit the graph" }).click(),
    steps: [opens("h"), chooses("f9 1 task", "F9-1")],
    shown: (page) => card(page, "F9"),
  },
  {
    wish: "a painted item, chosen after a group above it is opened",
    hash: "?open=h",
    files: tallAbove,
    steps: [opens("g"), chooses("next 1 task", "NEXT-1")],
    shown: (page) => card(page, "NEXT"),
  },
  {
    wish: "a group opened after the search for a phase deep in another group",
    hash: "",
    files: tallAbove,
    steps: [chooses("f35 1 task", "F35-1"), opens("h")],
    shown: (page) => box(page, "g:h"),
  },
  {
    wish: "another item of the chosen phase, whose card was panned away, chosen after a group is opened",
    hash: "?open=h&phase=NEXT&item=NEXT-1",
    files: tallAbove,
    steps: [pansAway("NEXT"), opens("g"), chooses("next 2 task", "NEXT-2")],
    shown: (page) => card(page, "NEXT"),
  },
]

for (const { wish, hash, files, before, steps, shown } of LATEST) {
  test(`G4: the latest wish is shown: ${wish}`, async ({ app, page }) => {
    await load(app, page, `#/project/harbour${hash}`, files?.())
    await before?.(page)
    await still(page, () => painted(page))
    await resize(page)
    await still(page, () => painted(page))
    await hold(page)
    for (const step of steps) await step(page)
    await pending(page)
    await place(page, async () => {}, page.locator(".react-flow__node").first())
    await release(page)
    await still(page, () => painted(page))
    expect(await inView(shown(page))).toBe(true)
  })
}

test("G4: the same search result chosen again brings its card back into view", async ({ app, page }) => {
  await load(app, page, "#/project/harbour?open=h&phase=NEXT&item=NEXT-1", tallAbove())
  await still(page, () => painted(page))
  await pansAway("NEXT")(page)
  const address = page.url()
  await chooses("next 1 task", "NEXT-1")(page)
  await expect.poll(() => inView(card(page, "NEXT"))).toBe(true)
  expect(page.url()).toBe(address)
})

test("G4: a drag before the page has read a new address keeps the view", async ({ app, page }) => {
  // The page hears nothing of its address while `deaf` is set.
  await page.addInitScript(() => {
    let deaf = false
    addEventListener("hashchange", (event) => void (deaf && event.stopImmediatePropagation()), true)
    Object.assign(window, {
      deafen: () => void (deaf = true),
      tell: () => {
        deaf = false
        dispatchEvent(new HashChangeEvent("hashchange"))
      },
    })
  })
  await load(app, page, "#/project/harbour", tallAbove())
  const group = box(page, "g:g")
  await place(page, () => painted(page), group)
  await page.evaluate(() => (window as unknown as { deafen(): void }).deafen())
  await box(page, "g:h").locator("[aria-expanded]").first().click()
  await nudge(page)
  const left = await place(page, async () => {}, group)
  await page.evaluate(() => (window as unknown as { tell(): void }).tell())
  await expect(card(page, "NEXT")).toHaveCount(1)
  expect(await place(page, () => painted(page), group)).toEqual(left)
})

test("G4: an address that only reorders the open groups keeps the view", async ({ app, page }) => {
  await load(app, page, "#/project/harbour?open=h,g", tallAbove())
  const group = box(page, "g:h")
  await place(page, () => painted(page), group)
  await nudge(page)
  const left = await place(page, () => painted(page), group)
  await page.evaluate(() => void (location.hash = "#/project/harbour?open=g,h"))
  await expect(page.getByTestId("graph")).toHaveAttribute("data-address", /open=g,h/)
  expect(await place(page, () => painted(page), group)).toEqual(left)
})
