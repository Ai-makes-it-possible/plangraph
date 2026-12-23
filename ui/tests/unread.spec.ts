/** What the page cannot read or cannot check is said. */
import type { Page } from "@playwright/test"
import { plan, type FixtureItem } from "./support/fixtures.ts"
import { Stub } from "./support/owner.ts"
import { extra, items } from "./support/questions.ts"
import { expect, test, touchTargets } from "./support/test.ts"

const COLOUR = "harbour:Q-COLOUR"
const UNREADABLE = "Your answer to this is saved, but this page cannot read it yet."
const ORDER_UNREADABLE = "A saved order is there, but this page cannot read it yet."
const UNCHECKED = "We could not check whether the question changed since."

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
const radio = (page: Page, name: string) => page.getByRole("radio", { name: new RegExp(`^${name}`) })
const words = (page: Page) => page.getByLabel("In your own words")
const status = (page: Page) => page.getByTestId("answer-status")
const yours = (page: Page) => page.getByTestId("your-answer")
const rowOf = (page: Page, key: string) => page.getByRole("list", { name: "Answered" }).locator(`[data-testid="question"][data-key="${key}"]`)
const count = (page: Page) => page.getByTestId("waiting-count")
const open = async (app: { open: (hash: string) => Promise<void> }, page: Page, key = COLOUR) => {
  await app.open(`#/questions/${key}`)
  await expect(page.getByTestId("question-view")).toBeVisible()
}

test("an answer the service cannot read is said to be saved, counts as answered and can be replaced", async ({ app, page }) => {
  await app.open("#/questions")
  const before = Number((await count(page).textContent())!.match(/\d+/)![0])
  const seq = service.unreadableElsewhere(COLOUR)
  service.unreadableElsewhere("harbour:GONE")
  await page.reload()
  await expect(rowOf(page, COLOUR)).toContainText(UNREADABLE)
  await expect(rowOf(page, COLOUR)).not.toContainText("If you do not answer")
  await expect(rowOf(page, "harbour:GONE")).toContainText(UNREADABLE)
  await expect(count(page)).toContainText(String(before - 1))
  await rowOf(page, COLOUR).getByRole("link").click()
  await expect(status(page)).toContainText(UNREADABLE)
  await expect(status(page)).not.toContainText("Not answered yet")
  await expect(page.getByTestId("otherwise")).toHaveCount(0)
  await expect(page.locator("input:checked")).toHaveCount(0)
  await touchTargets(page)
  await radio(page, "Green").click()
  await button(page, "Save answer").click()
  await expect(yours(page)).toHaveText("Your answer: Green")
  await expect(status(page)).not.toContainText(UNREADABLE)
  expect(service.posts.map((p) => p.body.replaces)).toEqual([seq])
})

test("a save that meets an answer the service cannot read says so and replaces it only on the next press", async ({ app, page }) => {
  await open(app, page)
  await words(page).fill("a dark one")
  const seq = service.unreadableElsewhere(COLOUR)
  service.unread = 500
  await button(page, "Save answer").click()
  await expect(status(page)).toContainText(UNREADABLE)
  await expect(words(page)).toHaveValue("a dark one")
  await button(page, "Save answer").click()
  await expect(status(page)).toContainText("Saved under your login")
  expect(service.posts.map((p) => p.body.replaces)).toEqual([0, seq])
})

test("an item that is gone from the plan says that its answer cannot be read", async ({ app, page }) => {
  service.unreadableElsewhere("harbour:GONE")
  await app.open("#/questions/harbour:GONE")
  await expect(page.getByText("There is no item harbour:GONE in the plan.")).toBeVisible()
  await expect(page.getByText(UNREADABLE)).toBeVisible()
})

test("an order the service cannot read is said, and can be replaced", async ({ app, page }) => {
  const seq = service.saveElsewhere(["harbour"])
  service.orderUnreadable = true
  await app.open("#/projects")
  await expect(page.getByTestId("order-status")).toHaveText(ORDER_UNREADABLE)
  await button(page, "Change order").click()
  await button(page, "Save").click()
  await expect(page.getByTestId("order-status")).not.toContainText(ORDER_UNREADABLE)
  expect(service.posts.map((p) => p.body.replaces)).toEqual([seq])
})

test("an order saved over one the service cannot read says so first", async ({ app, page }) => {
  await app.open("#/projects")
  await button(page, "Change order").click()
  service.saveElsewhere(["harbour"])
  service.orderUnreadable = true
  await button(page, "Save").click()
  await expect(page.getByTestId("order-status")).toContainText("Not saved: a saved order is there that this page cannot read")
  await button(page, "Save").click()
  await expect(page.getByTestId("order-status")).toContainText("Saved under your login")
})

test("a 409 that does not say whether the question changed says that it could not be checked", async ({ app, page }) => {
  await open(app, page)
  await words(page).fill("a dark one")
  service.unchecked = true
  service.answerElsewhere(COLOUR, ["green"])
  await button(page, "Save answer").click()
  await expect(status(page)).toContainText(`: Green. ${UNCHECKED} Replace it with yours?`)
})

test("an answer whose change is not known gets the care of a changed one", async ({ app, page }) => {
  service.unchecked = true
  service.answerElsewhere(COLOUR, ["green"])
  await open(app, page)
  await expect(page.getByTestId("changed")).toHaveText(`${UNCHECKED} You can answer it again below.`)
  await expect(page.locator("input:checked")).toHaveCount(0)
  await expect(page.getByTestId("question-text")).toBeVisible()
  await page.getByRole("link", { name: "All questions" }).click()
  await expect(rowOf(page, COLOUR)).toContainText(UNCHECKED)
})

const readAgain = (page: Page) => page.evaluate(() => dispatchEvent(new Event("focus")))
/** A save that meets a newer answer: "green". */
async function conflict(app: { open: (hash: string) => Promise<void> }, page: Page) {
  await open(app, page)
  await words(page).fill("a dark one")
  service.answerElsewhere(COLOUR, ["green"])
  await button(page, "Save answer").click()
  await expect(status(page)).toContainText(": Green. Replace it with yours?")
}

test("a later reading that cannot read the answer ends the conflict with an older one", async ({ app, page }) => {
  await conflict(app, page)
  const seq = service.unreadableElsewhere(COLOUR)
  await readAgain(page)
  await expect(status(page)).toHaveText(UNREADABLE)
  await expect(button(page, "Keep that answer")).toHaveCount(0)
  await expect(button(page, "Replace it")).toHaveCount(0)
  await page.getByRole("link", { name: "All questions" }).click()
  await expect(rowOf(page, COLOUR)).toContainText(UNREADABLE)
  await rowOf(page, COLOUR).getByRole("link").click()
  await page.reload()
  await expect(status(page)).toHaveText(UNREADABLE)
  await expect(words(page)).toHaveValue("a dark one")
  await button(page, "Save answer").click()
  await expect(status(page)).toContainText("Saved under your login")
  expect(service.posts.map((p) => p.body.replaces)).toEqual([0, seq])
})

test("a later reading with a newer answer is what the conflict shows and replaces", async ({ app, page }) => {
  await conflict(app, page)
  const seq = service.answerElsewhere(COLOUR, ["blue"]).seq
  await readAgain(page)
  await expect(status(page)).toContainText(": Blue. Replace it with yours?")
  await button(page, "Replace it").click()
  await expect(yours(page)).toHaveText("Your answer: a dark one")
  expect(service.posts.map((p) => p.body.replaces)).toEqual([0, seq])
})

test("a later reading that cannot read the order ends the conflict with an older one", async ({ app, page }) => {
  await app.open("#/projects")
  await button(page, "Change order").click()
  service.saveElsewhere(["harbour"])
  await button(page, "Save").click()
  await expect(button(page, "Keep the newer order")).toBeVisible()
  const seq = service.saveElsewhere(["harbour"])
  service.orderUnreadable = true
  await readAgain(page)
  await expect(page.getByTestId("order-status")).toHaveText(ORDER_UNREADABLE)
  await expect(button(page, "Keep the newer order")).toHaveCount(0)
  await button(page, "Save").click()
  await expect(page.getByTestId("order-status")).toContainText("Saved under your login")
  expect(service.posts.at(-1)!.body.replaces).toBe(seq)
})

/** Read the state anew and wait for the reply. */
const readAndWait = async (page: Page) => {
  const reply = page.waitForResponse("**/next/api/state")
  await readAgain(page)
  await (await reply).finished()
}

test("after a 409 only a press sends the draft, also after a reload", async ({ app, page }) => {
  await conflict(app, page)
  await page.reload()
  await expect(yours(page)).toHaveText("Your answer: Green")
  await readAndWait(page)
  await expect(button(page, "Save answer")).toBeEnabled()
  await expect(words(page)).toHaveValue("a dark one")
  expect(service.posts).toHaveLength(1)
  await button(page, "Save answer").click()
  await expect(status(page)).toContainText(": Green. Replace it with yours?")
  expect(service.posts.map((p) => p.body.replaces)).toEqual([0, 0])
})

test("a draft aims at the unreadable row of the last reading", async ({ app, page }) => {
  await conflict(app, page)
  service.unreadableElsewhere(COLOUR)
  await readAndWait(page)
  await expect(status(page)).toHaveText(UNREADABLE)
  const seq = service.unreadableElsewhere(COLOUR)
  await readAndWait(page)
  await button(page, "Save answer").click()
  await expect(status(page)).toContainText("Saved under your login")
  expect(service.posts.map((p) => p.body.replaces)).toEqual([0, seq])
})

test("a refused request is not repeated against an older row than the last reading names", async ({ app, page }) => {
  await open(app, page)
  await words(page).fill("a dark one")
  service.fail = ["refuse"]
  await button(page, "Save answer").click()
  await expect(status(page)).toContainText("Not saved")
  const seq = service.unreadableElsewhere(COLOUR)
  await readAndWait(page)
  await button(page, "Save answer").click()
  await expect(status(page)).toContainText("Saved under your login")
  expect(service.posts.map((p) => p.body.replaces)).toEqual([0, seq])
})

test("an order draft aims at the unreadable row of the last reading", async ({ app, page }) => {
  service.saveElsewhere(["harbour"])
  service.orderUnreadable = true
  await app.open("#/projects")
  await button(page, "Change order").click()
  const seq = service.saveElsewhere(["harbour"])
  service.orderUnreadable = true
  await readAndWait(page)
  await button(page, "Save").click()
  await expect(page.getByTestId("order-status")).toContainText("Saved under your login")
  expect(service.posts.map((p) => p.body.replaces)).toEqual([seq])
})
