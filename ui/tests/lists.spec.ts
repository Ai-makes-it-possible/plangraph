import type { Page } from "@playwright/test"
import { plan, type FixtureItem } from "./support/fixtures.ts"
import { Stub } from "./support/owner.ts"
import { extra, items } from "./support/questions.ts"
import { expect, noSidewaysOverflow, test } from "./support/test.ts"

const COLOUR = "harbour:Q-COLOUR"
const listed = (key: string, title: string) => ({ key, title })
const FIRST = [listed("harbour:PAINT", "Paint the signs"), listed("orchard:PRUNE", "Prune the trees <b>today</b>")]
/** Green frees the listed items. */
const list = (sha256: string, entries = FIRST) => ({ option: "green", sha256, items: entries })

let service: Stub
let file: FixtureItem[]

test.beforeEach(async ({ app, page }) => {
  file = items()
  app.files = { "plan.json": plan(file, extra), "groups.json": { schema: 1, groups: [] } }
  service = new Stub()
  service.items = structuredClone(file)
  service.lists[COLOUR] = list("one")
  await service.attach(page)
})
test.afterEach(() => {
  expect(service.wrong).toEqual([])
})

const open = async (app: { open: (hash: string) => Promise<void> }, page: Page) => {
  await app.open(`#/questions/${COLOUR}`)
  await expect(page.getByTestId("lift-list")).toBeVisible()
}
const rows = (page: Page) => page.getByTestId("lift-list").getByRole("listitem")
const radio = (page: Page, name: string) => page.getByRole("radio", { name: new RegExp(`^${name}`) })
const save = (page: Page) => page.getByRole("button", { name: "Save answer", exact: true })
const status = (page: Page) => page.getByTestId("answer-status")

test("shows exactly the keys and titles of the list", async ({ app, page }) => {
  await open(app, page)
  await expect(rows(page)).toHaveText(FIRST.map((each) => `${each.title}${each.key}`))
  const label = (file.find((i) => i.key === COLOUR)!.choices as { options: { id: string; label: string }[] }).options.find((o) => o.id === "green")!.label
  await expect(page.getByTestId("lift-list").getByRole("heading")).toHaveText(`“${label}” frees 2 items`)
  await noSidewaysOverflow(page)
})

test("sends the shown hash with the answer", async ({ app, page }) => {
  await open(app, page)
  await radio(page, "Green").click()
  await save(page).click()
  await expect(status(page)).toContainText("Saved under your login")
  expect(service.posts.map((p) => p.body.lift_shown)).toEqual(["one"])
})

test("the test login can save its answer without seeing or applying the owner's lift list", async ({ app, page }) => {
  service.login = "probe"
  service.testKey = COLOUR
  await app.open(`#/questions/${COLOUR}`)
  await expect(page.getByRole("button", { name: "Signed in as probe" })).toBeVisible()
  await expect(page.getByTestId("lift-list")).toHaveCount(0)
  await radio(page, "Green").click()
  await save(page).click()
  await expect(status(page)).toContainText("Saved under your login")
  expect(service.posts.map((post) => [post.login, post.body.lift_shown])).toEqual([["probe", undefined]])
})

test("a list changed meanwhile is shown anew and nothing is saved", async ({ app, page }) => {
  await open(app, page)
  await radio(page, "Green").click()
  service.lists[COLOUR] = list("two", FIRST.slice(1))
  await save(page).click()
  await expect(status(page)).toContainText("The question has changed. Please read it again.")
  await expect(rows(page)).toHaveCount(1)
  await expect(radio(page, "Green")).not.toBeChecked()
  await expect(save(page)).toBeDisabled()
  expect(service.answers).toEqual({})

  await radio(page, "Green").click()
  await save(page).click()
  await expect(status(page)).toContainText("Saved under your login")
  expect(service.posts.map((p) => p.body.lift_shown)).toEqual(["one", "two"])
})

test("a choice saved before the list is selected again for the list", async ({ app, page }) => {
  service.answerElsewhere(COLOUR, ["green"], "a note")
  await open(app, page)
  await expect(page.getByTestId("your-answer")).toContainText("a note")
  await expect(radio(page, "Green")).not.toBeChecked()
  // Taking the words back leaves no choice behind, so there is nothing to save.
  await page.getByLabel("In your own words").fill("")
  await expect(radio(page, "Green")).not.toBeChecked()
  await expect(save(page)).toBeDisabled()
  expect(service.posts).toEqual([])

  await radio(page, "Green").click()
  await save(page).click()
  await expect(status(page)).toContainText("Saved under your login")
  expect(service.posts.map((p) => [p.body.options, p.body.lift_shown])).toEqual([[["green"], "one"]])
})
