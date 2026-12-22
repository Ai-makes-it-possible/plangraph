import { expect, type Page } from "@playwright/test"

/**
 * The graph has painted the scene of the address: nothing newer is being laid out, it shows open
 * what the address says, and without an opened phase nothing else.
 */
export const painted = (page: Page) =>
  expect
    .poll(() =>
      page
        .getByTestId("graph")
        .first()
        .evaluate((el: HTMLElement) => {
          const query = new URLSearchParams(location.hash.split("?")[1] ?? "")
          const asked = (query.get("open") ?? "").split(",").filter(Boolean)
          const shown = (el.dataset.open ?? "").split(",").filter(Boolean)
          return (
            !el.dataset.pending &&
            el.dataset.ready === el.dataset.scene &&
            asked.every((id) => shown.includes(id)) &&
            (query.has("phase") || shown.every((id) => asked.includes(id)))
          )
        }),
    )
    .toBe(true)
