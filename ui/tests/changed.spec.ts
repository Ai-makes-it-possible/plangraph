import type { Page } from "@playwright/test"
import { plan, type FixtureItem } from "./support/fixtures.ts"
import { digestOf, Stub } from "./support/owner.ts"
import { extra, items } from "./support/questions.ts"
import { expect, noSidewaysOverflow, test, touchTargets } from "./support/test.ts"

const COLOUR = "harbour:Q-COLOUR"
const SENTENCE = "The question has changed. Please read it again."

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

const status = (page: Page) => page.getByTestId("answer-status")
const button = (page: Page, name: string) => page.getByRole("button", { name, exact: true })
const radio = (page: Page, name: string) => page.getByRole("radio", { name: new RegExp(`^${name}`) })
const words = (page: Page) => page.getByLabel("In your own words")
const title = (page: Page) => page.getByRole("heading", { level: 1 })
const colour = (items: FixtureItem[]) => items.find((i) => i.key === COLOUR)!
type Choices = { options: { id: string; label: string; consequence: string }[] }

/** The keeper changes the title and what "Green" leads to; the plan file still has the old text. */
function reword() {
  const item = colour(service.items)
  item.title = "Which colour should the new signs have?"
  ;(item.choices as Choices).options[1]!.consequence = "It fades within a year."
  return item
}

const open = async (app: { open: (hash: string) => Promise<void> }, page: Page) => {
  await app.open(`#/questions/${COLOUR}`)
  await expect(page.getByTestId("question-view")).toBeVisible()
}

test("an answer to a changed question is not stored; the question is shown as it is now", async ({ app, page }) => {
  await open(app, page)
  await radio(page, "Green").click()
  await words(page).fill("a dark one")
  const item = reword()
  await button(page, "Save answer").click()
  await expect(status(page)).toHaveText(SENTENCE)
  await expect(title(page)).toHaveText(item.title)
  // Also on a small screen, the new title and the sentence are in sight after the press further down.
  await expect(title(page)).toBeInViewport({ ratio: 1 })
  await expect(status(page)).toBeInViewport({ ratio: 1 })
  await expect(page.getByTestId("question-view")).toContainText("It fades within a year.")
  await expect(radio(page, "Green")).not.toBeChecked()
  await expect(words(page)).toHaveValue("a dark one")
  expect(service.answers).toEqual({})
  await expect(page.getByText("Saved under")).toHaveCount(0)
  await noSidewaysOverflow(page)
  await touchTargets(page)

  await radio(page, "Green").click()
  await button(page, "Save answer").click()
  await expect(status(page)).toContainText("Saved under your login")
  const [first, second] = service.posts.map((p) => p.body)
  expect(second!.request_id).not.toBe(first!.request_id)
  expect(first!.shown).toBe(digestOf(colour(file)))
  expect(second!.shown).toBe(digestOf(item))
})

test("a chosen option that reads the same stays chosen", async ({ app, page }) => {
  await open(app, page)
  await radio(page, "Blue").click()
  reword()
  await button(page, "Save answer").click()
  await expect(status(page)).toHaveText(SENTENCE)
  await expect(radio(page, "Blue")).toBeChecked()
  await button(page, "Save answer").click()
  await expect(status(page)).toContainText("Saved under your login")
  expect(service.posts[1]!.body).toMatchObject({ options: ["blue"] })
})

test("the newer question stays until the plan file has the same text", async ({ app, page }) => {
  await open(app, page)
  await words(page).fill("a dark one")
  const item = reword()
  await button(page, "Save answer").click()
  await expect(title(page)).toHaveText(item.title)
  // The file is still the old one.
  await page.reload()
  await expect(title(page)).toHaveText(item.title)
  await expect(words(page)).toHaveValue("a dark one")
  await page.getByRole("link", { name: "All questions" }).click()
  await expect(page.getByRole("list", { name: "Waiting for your answer" })).toContainText(item.title)

  app.files["plan.json"] = plan(structuredClone(service.items), extra)
  await page.reload()
  await expect(page.getByRole("list", { name: "Waiting for your answer" })).toContainText(item.title)
  // From then on the file counts again.
  colour(service.items).title = "Which colour, after all?"
  app.files["plan.json"] = plan(structuredClone(service.items), extra)
  await page.reload()
  await expect(page.getByRole("list", { name: "Waiting for your answer" })).toContainText("Which colour, after all?")
})
