/** What the page says of whether a saved answer was taken; it says nothing of a delivery. */
import type { Page } from "@playwright/test"
import { plan } from "./support/fixtures.ts"
import { Stub, type StoredAnswer } from "./support/owner.ts"
import { extra, items } from "./support/questions.ts"
import { expect, test } from "./support/test.ts"

const COLOUR = "harbour:Q-COLOUR"

let service: Stub

test.beforeEach(async ({ app, page }) => {
  const file = items()
  app.files = { "plan.json": plan(file, extra), "groups.json": { schema: 1, groups: [] } }
  service = new Stub()
  service.items = structuredClone(file)
  await service.attach(page)
})

const way = (page: Page) => page.getByTestId("delivery")
const listed = (page: Page) => page.locator(`[data-testid="question"][data-key="${COLOUR}"]`)
const show = async (app: { open: (hash: string) => Promise<void> }, page: Page, over: Partial<StoredAnswer>) => {
  service.answerElsewhere(COLOUR, ["green"], "", over)
  await app.open(`#/questions/${COLOUR}`)
  await expect(page.getByTestId("your-answer")).toBeVisible()
}

test("a saved answer that was not taken says only that", async ({ app, page }) => {
  await show(app, page, { taken_at: null })
  await expect(way(page)).toHaveText(["Not read by desk yet"])
  await app.open("#/questions")
  await expect(listed(page)).toContainText("Not read by desk yet")
})

test("a taken answer has the time of the take, or says that it is not known", async ({ app, page }) => {
  await show(app, page, { delivery: "confirmed", taken_at: "2030-01-02T10:09:00Z" })
  await expect(way(page)).toHaveText(["Taken by desk, 2030-01-02 10:09 UTC"])
  await app.open("#/questions")
  await expect(listed(page)).toContainText("Taken by desk")
  service.answerElsewhere(COLOUR, ["green"], "", { delivery: "confirmed", taken_at: null })
  await app.open(`#/questions/${COLOUR}`)
  await page.reload()
  await expect(way(page)).toHaveText(["Taken by desk, time not known"])
})

test("a service that says no time of a take is not said to know none", async ({ app, page }) => {
  await show(app, page, { delivery: "confirmed" })
  await expect(way(page)).toHaveText(["Taken by desk"])
})
