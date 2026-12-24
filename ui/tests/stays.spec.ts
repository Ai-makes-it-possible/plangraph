/** A question that was ready stays answerable, and nothing false is said about what happens without an answer. */
import type { Page } from "@playwright/test"
import { plan } from "./support/fixtures.ts"
import { Stub } from "./support/owner.ts"
import { extra, FENCE_HAPPENS, four, inDays, PIERS_HOLDS, PIERS_WAITS } from "./support/questions.ts"
import { expect, noSidewaysOverflow, test, touchTargets } from "./support/test.ts"

let service: Stub

test.beforeEach(async ({ app, page }) => {
  const file = four()
  app.files = { "plan.json": plan(file, extra), "groups.json": { schema: 1, groups: [] } }
  service = new Stub()
  service.items = structuredClone(file)
  await service.attach(page)
})
test.afterEach(() => {
  expect(service.wrong).toEqual([])
})

const row = (page: Page, id: string) => page.locator(`[data-testid="question"][data-key$=":${id}"]`)
const option = (page: Page, name: string) => page.locator("label", { has: page.getByRole("radio", { name: new RegExp(`^${name}`) }) })
const marksOf = (page: Page, name: string) => option(page, name).getByTestId("mark")
const view = async (app: { open: (hash: string) => Promise<void> }, page: Page, key: string) => {
  await app.open(`#/questions/${key}`)
  await expect(page.getByTestId("question-view")).toBeVisible()
}
/** The words of a cut end at a word and in "…". */
const cutOf = async (shown: string, whole: string) => {
  expect(shown.endsWith("…"), shown).toBe(true)
  const head = shown.slice(0, -1)
  expect(head.length).toBeLessThanOrEqual(100)
  expect(whole.startsWith(`${head} `), shown).toBe(true)
}

test("all four wait, near deadlines first, and each row says what is so", async ({ app, page }) => {
  await app.open("#/questions")
  await expect(page.getByTestId("waiting-count")).toHaveText("4 questions wait for your answer")
  const rows = page.getByRole("list", { name: "Waiting for your answer" }).getByTestId("question")
  await expect(rows).toHaveCount(4)
  expect(await rows.evaluateAll((all) => all.map((r) => r.getAttribute("data-key")))).toEqual([
    "harbour:Q-LIGHT",
    "orchard:Q-FENCE",
    "harbour:Q-PIERS",
    "orchard:Q-PUMP",
  ])
  await expect(page.getByRole("button", { name: /^Not ready to answer/ })).toHaveCount(0)
  await expect(page.getByText("Blocks 0")).toHaveCount(0)

  await expect(row(page, "Q-LIGHT")).toContainText("Blocks 1 item")
  await expect(row(page, "Q-LIGHT").getByTestId("holds")).toHaveCount(0)
  await expect(row(page, "Q-LIGHT").getByTestId("otherwise")).toHaveText(`If you do not answer by ${inDays(3)}: Keep the old lamps`)
  await expect(row(page, "Q-LIGHT").getByTestId("checked")).toHaveText("Not checked in the running system.")

  // What happens without an answer stands whole, on every size.
  const fence = row(page, "Q-FENCE").getByTestId("otherwise")
  await expect(fence).toHaveText(`If you do not answer: ${FENCE_HAPPENS}`)
  expect(await fence.evaluate((line) => line.scrollHeight - line.clientHeight)).toBeLessThanOrEqual(0)
  await expect(row(page, "Q-FENCE").getByTestId("checked")).toHaveText("Checked 1 hour ago: the fence walk")
  await expect(row(page, "Q-FENCE").getByTestId("checked")).not.toHaveClass(/text-warn/)

  const piers = (await row(page, "Q-PIERS").getByTestId("holds").innerText()).replace("It holds up: ", "")
  await cutOf(piers, PIERS_HOLDS)
  await expect(row(page, "Q-PIERS").getByTestId("checked")).toHaveText("Checked 2 days ago: the crew calendar")
  await expect(row(page, "Q-PIERS").getByTestId("checked")).toHaveClass(/text-warn/)

  await expect(row(page, "Q-PUMP").getByTestId("checked")).toHaveText("Checked 1 day ago: the pump log")
  await expect(row(page, "Q-PUMP").getByTestId("holds")).toHaveText("It holds up: the watering of the young trees")
  await expect(page.getByText("it waits")).toHaveCount(0)
  await noSidewaysOverflow(page)
  await touchTargets(page)
})

test("where the recommendation differs from the default, each option has its own mark", async ({ app, page }) => {
  await view(app, page, "harbour:Q-LIGHT")
  await expect(marksOf(page, "Keep the old lamps")).toHaveText(["taken without an answer"])
  await expect(marksOf(page, "New lamps")).toHaveText(["recommended"])
  await expect(page.getByTestId("otherwise")).toHaveText(`Without your answer by ${inDays(3)}: Keep the old lamps.`)
  await expect(page.getByTestId("blocks")).toContainText("Blocks 1 item")
  await expect(page.getByTestId("blocks")).toContainText("It holds up: the wiring of the quay")
  await expect(page.getByTestId("checked")).toHaveText("Not checked in the running system.")
  await noSidewaysOverflow(page)
  await touchTargets(page)
})

test("without a default the text for it is shown whole, and the older words read after it", async ({ app, page }) => {
  await view(app, page, "harbour:Q-PIERS")
  await expect(page.getByTestId("otherwise")).toHaveText(`Without your answer: ${PIERS_WAITS}`)
  await expect(marksOf(page, "North pier")).toHaveText(["recommended"])
  await expect(marksOf(page, "South pier")).toHaveCount(0)
  await expect(page.getByText("No recommendation")).toHaveCount(0)
  await expect(page.getByTestId("blocks")).toHaveText(`It holds up: ${PIERS_HOLDS}`)
  await expect(page.getByText("Blocks 0")).toHaveCount(0)
  await expect(page.getByTestId("checked")).toHaveClass(/text-warn/)
})

test("a text that names a day is shown as it is, and nothing is said to be taken", async ({ app, page }) => {
  await view(app, page, "orchard:Q-FENCE")
  await expect(page.getByTestId("otherwise")).toHaveText(`Without your answer: ${FENCE_HAPPENS}`)
  await expect(page.getByTestId("mark")).toHaveCount(0)
  await expect(page.getByText(/this waits|was taken/)).toHaveCount(0)
})

test("a question with an old check can still be answered; an old default is not called recommended", async ({ app, page }) => {
  await view(app, page, "orchard:Q-PUMP")
  await expect(marksOf(page, "Leave it off")).toHaveText(["taken without an answer"])
  await expect(page.getByTestId("mark")).toHaveCount(1)
  await expect(page.getByTestId("not-ready")).toHaveCount(0)
  await page.getByRole("radio", { name: /^Run it/ }).click()
  await page.getByRole("button", { name: "Save answer" }).click()
  await expect(page.getByTestId("answer-status")).toContainText("Saved under your login")
})
