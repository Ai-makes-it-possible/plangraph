import { expect, type Page } from "@playwright/test"

/**
 * The graph has painted the picture of the present address: the page stands at that address and
 * nothing newer is being laid out.
 */
export const painted = (page: Page) =>
  expect
    .poll(() =>
      page
        .getByTestId("graph")
        .first()
        .evaluate((el: HTMLElement) => el.dataset.address === location.hash && !el.dataset.pending && el.dataset.ready === el.dataset.scene),
    )
    .toBe(true)

/** Where the graph is looked at from, as the page writes it. */
export const viewOf = (page: Page) =>
  page.evaluate(() => document.querySelector<HTMLElement>('[data-testid="graph"] .react-flow__viewport')!.style.transform)

/** Ten frames in a row with the same view. Frames are counted, not milliseconds. */
const rest = (page: Page) =>
  page.evaluate(
    () =>
      new Promise<void>((done) => {
        const view = () => document.querySelector<HTMLElement>('[data-testid="graph"] .react-flow__viewport')!.style.transform
        let last = view()
        let same = 0
        const frame = () => {
          const now = view()
          same = now === last ? same + 1 : 0
          last = now
          if (same === 10) done()
          else requestAnimationFrame(frame)
        }
        requestAnimationFrame(frame)
      }),
  )

/**
 * The view of the graph has come to rest after a step. A view at rest also is one that has not
 * started to move yet, so `reached` first waits for the sign that the step has arrived in the page.
 */
export async function still(page: Page, reached: () => Promise<unknown>) {
  await reached()
  await rest(page)
}

/** Called before a step that moves the graph; gives the sign that the view has left its place. */
export async function moving(page: Page) {
  await rest(page)
  const from = await viewOf(page)
  return () => expect.poll(() => viewOf(page)).not.toBe(from)
}
