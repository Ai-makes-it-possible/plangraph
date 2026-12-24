// What the reader's own hand does to a move of the graph.
import { chained } from "./support/fixtures.ts"
import { painted, still, viewOf } from "./support/painted.ts"
import { expect, test } from "./support/test.ts"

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
