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

/**
 * The view of the graph has come to rest. A move starts within a few frames of what causes it
 * and changes the view on every frame until it ends, so a view that stays for ten frames is
 * done. Frames are counted, not milliseconds: a busy machine makes both slower alike.
 */
export const still = (page: Page) =>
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
