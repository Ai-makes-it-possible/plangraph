import type { Page } from "@playwright/test"

/** Releases the mouse and waits for d3-drag's click suppression to clear (plangraph:GRAPH-CLICK-LOST-RIGHT-AFTER-A-DRAG). */
export async function endGraphDrag(page: Page) {
  await page.mouse.up()
  await page.evaluate(() => new Promise<void>((resolve) => window.setTimeout(resolve, 0)))
}
