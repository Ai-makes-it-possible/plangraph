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
