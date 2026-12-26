import type { Page } from "@playwright/test"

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
