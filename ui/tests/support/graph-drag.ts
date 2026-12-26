import { expect, type Locator, type Page } from "@playwright/test"
import { manyFinished } from "./fixtures.ts"
import { painted, still } from "./painted.ts"
import type { App } from "./test.ts"

/** Capture window and document delivery, including clicks stopped on their way to the document. */
export async function graphEvents(page: Page) {
  const trace = await page.evaluateHandle(() => {
    const events: object[] = []
    const targetName = (target: EventTarget | null) =>
      target instanceof Element
        ? { tag: target.tagName, box: target.closest("[data-box]")?.getAttribute("data-box"), class: target.getAttribute("class") }
        : null
    for (const [where, target] of [["window", window], ["document", document]] as const) {
      for (const type of ["pointerdown", "pointerup", "click"]) {
        target.addEventListener(type, (event) => {
          const mouse = event as MouseEvent
          const { clientX: x, clientY: y } = mouse
          events.push({ where, type, x, y, target: targetName(mouse.target), hit: targetName(document.elementFromPoint(x, y)), hash: location.hash })
          if (events.length > 80) events.shift()
        }, true)
      }
    }
    return events
  })
  return () => trace.jsonValue()
}

/** Releases the mouse and waits for d3-drag's click suppression to clear (plangraph:GRAPH-CLICK-LOST-RIGHT-AFTER-A-DRAG). */
export async function endGraphDrag(page: Page) {
  await page.mouse.up()
  await page.evaluate(() => new Promise<void>((resolve) => window.setTimeout(resolve, 0)))
}

/** Click the visible part of a group after panning and attempting to scroll its clipped part into view. */
export async function clickAfterGraphDrag(page: Page, button: Locator, drag: () => Promise<void>) {
  const watch = await button.evaluateHandle((button) => {
    const pane = button.closest(".react-flow")!
    const viewport = pane.querySelector<HTMLElement>(".react-flow__viewport")!
    const positions = new Set<string>()
    /** Sample screen placement as well as the transform, which stays the same during native scrolling. */
    const sample = () => {
      const { x, y } = button.getBoundingClientRect()
      positions.add(JSON.stringify({ x, y, transform: viewport.style.transform }))
    }
    let frame = 0
    /** Capture each frame from drag release through the group click. */
    const tick = () => {
      sample()
      frame = requestAnimationFrame(tick)
    }
    addEventListener("pointerup", tick, { capture: true, once: true })
    return { pane, button, sample, positions, stop: () => cancelAnimationFrame(frame) }
  })
  try {
    await drag()
    const point = await watch.evaluate(({ pane, button, sample, stop }) => {
      const graph = pane.getBoundingClientRect()
      const card = button.getBoundingClientRect()
      const right = Math.min(graph.right, card.right)
      const left = Math.max(graph.left, card.left)
      const top = Math.max(graph.top, card.top)
      const bottom = Math.min(graph.bottom, card.bottom)
      if (card.right <= graph.right || right <= left || bottom <= top) throw new Error("Expected a partly clipped group")
      addEventListener("click", () => {
        sample()
        stop()
      }, { capture: true, once: true })
      sample()
      // Chromium can run the native scroll and its scroll handler between adjacent frame samples.
      button.scrollIntoView({ block: "end", inline: "end" })
      sample()
      return { x: (left + right) / 2, y: (top + bottom) / 2 }
    })
    await page.mouse.click(point.x, point.y)
    const positions = await watch.evaluate(({ positions }) => [...positions])
    expect(positions, "group positions from drag release through click").toHaveLength(1)
  } finally {
    await watch.evaluate(({ stop }) => stop())
    await watch.dispose()
  }
}

/** Zoom, and the point of the picture in the middle of the graph. */
export const looking = (page: Page) =>
  page.evaluate(() => {
    const view = document.querySelector('[data-testid="graph"]')!.getBoundingClientRect()
    const m = new DOMMatrix(getComputedStyle(document.querySelector('[data-testid="graph"] .react-flow__viewport')!).transform)
    return { zoom: m.a, x: (view.width / 2 - m.e) / m.a, y: (view.height / 2 - m.f) / m.a }
  })

/** Check whether the element matching a CSS selector fits inside the selected container. */
export const within = (page: Page, selector: string, container = '[data-testid="graph"]') =>
  page.evaluate(
    ([selector, container]) => {
      const outer = document.querySelector(container!)!.getBoundingClientRect()
      const r = document.querySelector(selector!)!.getBoundingClientRect()
      return r.left >= outer.left - 1 && r.right <= outer.right + 1 && r.top >= outer.top - 1 && r.bottom <= outer.bottom + 1
    },
    [selector, container],
  )

/** Drags the empty ground of the graph. */
export async function pan(page: Page, dx: number, dy: number) {
  const view = (await page.getByTestId("graph").first().boundingBox())!
  await page.mouse.move(view.x + 6, view.y + view.height - 6)
  await page.mouse.down()
  await page.mouse.move(view.x + 6 + dx, view.y + view.height - 6 + dy, { steps: 5 })
  await endGraphDrag(page)
}

/** Pans down to bring the target's bottom inside the graph. */
export async function panDownTo(page: Page, target: Locator) {
  const canvas = (await page.getByTestId("graph").first().boundingBox())!
  const box = (await target.boundingBox())!
  const distance = box.y + box.height - (canvas.y + canvas.height) + 12
  for (let left = distance; left > 0; left -= 200) await pan(page, 0, -Math.min(left, 200))
}

/** The button that shows or hides finished phases. */
export const fold = (page: Page) => page.getByTestId("finished-fold")
/** Where the line of the finished phases, or another box, lies on the screen, once the view is at rest. */
export async function place(page: Page, reached: () => Promise<unknown> = () => painted(page), box = fold(page)) {
  await still(page, reached)
  const { x, y } = (await box.boundingBox())!
  return { x: Math.round(x), y: Math.round(y) }
}

/** Loads a graph whose layout worker the test can pause. */
export async function load(app: App, page: Page, hash: string, files: App["files"] = manyFinished()) {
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

/** Drags the ground of the graph up and to the right. */
export async function nudge(page: Page, up = 40, right = 40) {
  const view = (await page.getByTestId("graph").boundingBox())!
  await page.mouse.move(view.x + 6, view.y + view.height - 6)
  await page.mouse.down()
  await page.mouse.move(view.x + 6 + right, view.y + view.height - 6 - up)
  await endGraphDrag(page)
}

/** Gives the window another size, so that no picture laid out before fits the next step. */
export async function resize(page: Page) {
  const { width, height } = page.viewportSize()!
  await page.setViewportSize({ width: width - 60, height })
}
/** Pauses messages to the graph layout worker. */
export const hold = (page: Page) => page.evaluate(() => (window as unknown as { hold(): void }).hold())
/** Sends the layout requests that were held. */
export const release = (page: Page) => page.evaluate(() => (window as unknown as { release(): void }).release())
/** Waits for the graph to mark a layout as pending. */
export const pending = (page: Page) => expect(page.getByTestId("graph")).toHaveAttribute("data-pending", "true")

/** Whether a box lies wholly in the graph. */
export const inView = (box: Locator) =>
  box.evaluate((el) => {
    const view = document.querySelector('[data-testid="graph"]')!.getBoundingClientRect()
    const r = el.getBoundingClientRect()
    return r.left >= view.left - 1 && r.right <= view.right + 1 && r.top >= view.top - 1 && r.bottom <= view.bottom + 1
  })
