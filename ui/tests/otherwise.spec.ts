import type { Page } from "@playwright/test"
import { plan, type FixtureItem } from "./support/fixtures.ts"
import { Stub } from "./support/owner.ts"
import { extra, items } from "./support/questions.ts"
import { expect, noSidewaysOverflow, test, touchTargets } from "./support/test.ts"

const COLOUR = "harbour:Q-COLOUR"

let service: Stub
let file: FixtureItem[]

test.beforeEach(async ({ app, page }) => {
  file = items()
  app.files = { "plan.json": plan(file, extra), "groups.json": { schema: 1, groups: [] } }
  service = new Stub()
  service.items = structuredClone(file)
  await service.attach(page)
})
test.afterEach(() => {
  expect(service.wrong).toEqual([])
})

const row = (page: Page, key: string) => page.locator(`[data-testid="question"][data-key="${key}"]`)
const short = (page: Page, key: string) => row(page, key).getByTestId("otherwise")

test("every row says shortly what happens without an answer", async ({ app, page }) => {
  await app.open("#/questions")
  await expect(short(page, COLOUR)).toHaveText("Taken after 2020-01-01: Blue")
  await expect(short(page, "harbour:Q-DAYS")).toHaveText("If you do not answer: it waits")
  await page.getByRole("button", { name: /^Not ready to answer/ }).click()
  await expect(short(page, "orchard:Q-STALE")).toHaveText("If you do not answer: Blue")
  await expect(row(page, "harbour:T-KEY")).toBeVisible()
  await expect(short(page, "harbour:T-KEY")).toHaveCount(0)
  await noSidewaysOverflow(page)
  await touchTargets(page)
})

test("the question says it above the options, and no more once it is answered", async ({ app, page }) => {
  await app.open(`#/questions/${COLOUR}`)
  const sentence = page.getByTestId("otherwise")
  await expect(sentence).toHaveText("No answer came by 2020-01-01, so this was taken: Blue. You can still change it.")
  const above = (await sentence.boundingBox())!
  expect(above.y).toBeLessThan((await page.getByRole("radio").first().boundingBox())!.y)
  await expect(page.getByText("recommended")).toHaveCount(1)
  await noSidewaysOverflow(page)
  await page.getByRole("radio", { name: /^Green/ }).click()
  await page.getByRole("button", { name: "Save answer" }).click()
  await expect(page.getByTestId("answer-status")).toContainText("Saved under your login")
  await expect(sentence).toHaveCount(0)
  await page.getByRole("link", { name: "All questions" }).click()
  await expect(row(page, COLOUR)).toBeVisible()
  await expect(short(page, COLOUR)).toHaveCount(0)
})

test("the reason for no default stands there too", async ({ app, page }) => {
  await app.open("#/questions/harbour:Q-DAYS")
  await expect(page.getByTestId("otherwise")).toHaveText("Without your answer this waits: the tides decide.")
})
