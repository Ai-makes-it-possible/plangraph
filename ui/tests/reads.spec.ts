/** Readings of the state that are under way together: which of their replies counts. */
import type { Page } from "@playwright/test"
import { plan, type FixtureItem } from "./support/fixtures.ts"
import { Stub } from "./support/owner.ts"
import { extra, items } from "./support/questions.ts"
import { expect, test } from "./support/test.ts"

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

const button = (page: Page, name: string) => page.getByRole("button", { name, exact: true })
const words = (page: Page) => page.getByLabel("In your own words")
const yours = (page: Page) => page.getByTestId("your-answer")
const open = async (app: { open: (hash: string) => Promise<void> }, page: Page) => {
  await app.open(`#/questions/${COLOUR}`)
  await expect(page.getByTestId("question-view")).toBeVisible()
}

/** Two reads that are under way together; each is answered when the test says. */
async function twoReads(page: Page, older: number | null, newer: number | null) {
  const release: (() => void)[] = []
  service.heldReads = [older, newer].map((status) => ({ status, after: new Promise<void>((done) => release.push(done)) }))
  const read = async () => {
    const before = service.reads
    await page.evaluate(() => dispatchEvent(new Event("focus")))
    await expect.poll(() => service.reads).toBe(before + 1)
  }
  await read()
  await read()
  const answer = async (which: number) => {
    const reply = page.waitForResponse("**/next/api/state")
    release[which]!()
    await reply
    await page.waitForTimeout(200)
  }
  return { older: () => answer(0), newer: () => answer(1) }
}

const NOT_REACHABLE = "Saving is not reachable now"
const NOT_OWNER = "Only the owner can save answers"

for (const order of ["older", "newer"] as const) {
  const first = order === "older" ? "the older one is answered first" : "the newer one is answered first"
  test(`a failed reading does not push aside the one under way since before it: ${first}`, async ({ app, page }) => {
    await open(app, page)
    await words(page).fill("a dark one")
    service.answerElsewhere(COLOUR, ["green"])
    const reads = await twoReads(page, null, 500)
    await reads[order]()
    await reads[order === "older" ? "newer" : "older"]()
    await expect(yours(page)).toHaveText("Your answer: Green")
    await expect(page.getByText(NOT_REACHABLE)).toHaveCount(0)
    await expect(button(page, "Save answer")).toBeVisible()
  })

  for (const refused of ["older", "newer"] as const) {
    test(`a refused login counts, here for the ${refused} reading, when ${first}`, async ({ app, page }) => {
      await open(app, page)
      const reads = await twoReads(page, refused === "older" ? 401 : null, refused === "newer" ? 403 : null)
      await reads[order]()
      await reads[order === "older" ? "newer" : "older"]()
      await expect(page.getByText(NOT_OWNER)).toBeVisible()
      await expect(button(page, "Save answer")).toHaveCount(0)
    })
  }
}

test("a reading that fails after all others were answered is still said", async ({ app, page }) => {
  await open(app, page)
  service.unread = 500
  await page.evaluate(() => dispatchEvent(new Event("focus")))
  await expect(page.getByText(NOT_REACHABLE)).toBeVisible()
})
