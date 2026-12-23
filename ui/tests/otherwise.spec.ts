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
  await expect(short(page, "harbour:Q-DAYS")).toHaveText("If you do not answer: the tides decide.")
  await page.getByRole("button", { name: /^Not ready to answer/ }).click()
  await expect(row(page, "orchard:Q-OLD")).toBeVisible()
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
  await expect(page.getByTestId("mark")).toHaveText(["taken without an answer"])
  await noSidewaysOverflow(page)
  await page.getByRole("radio", { name: /^Green/ }).click()
  await page.getByRole("button", { name: "Save answer" }).click()
  await expect(page.getByTestId("answer-status")).toContainText("Saved under your login")
  await expect(sentence).toHaveCount(0)
  await page.getByRole("link", { name: "All questions" }).click()
  await expect(row(page, COLOUR)).toBeVisible()
  await expect(short(page, COLOUR)).toHaveCount(0)
})

test("what was taken is said only after a read of the answers that was made after the deadline", async ({ app, page }) => {
  await page.clock.install({ time: new Date("2030-01-05T23:59:00Z") })
  ;(file.find((i) => i.key === COLOUR)!.choices as { deadline: string }).deadline = "2030-01-05"
  app.files["plan.json"] = plan(file, extra)
  await app.open(`#/questions/${COLOUR}`)
  const sentence = page.getByTestId("otherwise")
  await expect(sentence).toHaveText("Without your answer by 2030-01-05: Blue.")
  // The button stands there only once the state has been read.
  await expect(page.getByRole("button", { name: "Save answer" })).toBeVisible()
  service.unread = 500
  await page.clock.fastForward(181_000)
  await expect(page.getByTestId("question-view")).toContainText("Deadline 2030-01-05, over")
  await expect(sentence).toHaveText("Without your answer by 2030-01-05: Blue.")
  await page.getByRole("link", { name: "All questions" }).click()
  await expect(short(page, COLOUR)).toHaveText("If you do not answer by 2030-01-05: Blue")

  service.unread = null
  await page.evaluate(() => dispatchEvent(new Event("focus")))
  await expect(short(page, COLOUR)).toHaveText("Taken after 2030-01-05: Blue")
  await row(page, COLOUR).getByRole("link").click()
  await expect(page.getByTestId("question-view")).toBeVisible()
  await expect(sentence).toHaveText("No answer came by 2030-01-05, so this was taken: Blue. You can still change it.")
})

test("a clock 40 seconds fast does not say too early what was taken", async ({ app, page }) => {
  // It is 23:59:30; the computer believes it is ten seconds past midnight.
  await page.clock.install({ time: new Date("2030-01-06T00:00:10Z") })
  ;(file.find((i) => i.key === COLOUR)!.choices as { deadline: string }).deadline = "2030-01-05"
  app.files["plan.json"] = plan(file, extra)
  await app.open(`#/questions/${COLOUR}`)
  await expect(page.getByRole("button", { name: "Save answer" })).toBeVisible()
  const sentence = page.getByTestId("otherwise")
  await expect(sentence).toHaveText("Without your answer by 2030-01-05: Blue.")
  await page.clock.fastForward(120_000)
  await expect(sentence).toHaveText("No answer came by 2030-01-05, so this was taken: Blue. You can still change it.")
})

test("the reason for no default stands there too", async ({ app, page }) => {
  await app.open("#/questions/harbour:Q-DAYS")
  await expect(page.getByTestId("otherwise")).toHaveText("Without your answer: the tides decide.")
})
