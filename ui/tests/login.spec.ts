/** What the page holds of one login is not shown to another, nor after the right to write ends. */
import type { Page } from "@playwright/test"
import { item, plan } from "./support/fixtures.ts"
import { Stub } from "./support/owner.ts"
import { extra, items } from "./support/questions.ts"
import { expect, test } from "./support/test.ts"

const COLOUR = "harbour:Q-COLOUR"
const SAVED = "Saved under your login, alex, 2030-01-02 10:00 UTC"
const PRIVATE = "Only for my own eyes"

let service: Stub

test.beforeEach(async ({ app, page }) => {
  const file = items()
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
const words = (page: Page) => page.getByLabel("In your own words")
const count = (page: Page) => page.getByTestId("question-count").filter({ visible: true })
const view = async (app: { open: (hash: string) => Promise<void> }, page: Page) => {
  await app.open(`#/questions/${COLOUR}`)
  await expect(page.getByTestId("question-view")).toBeVisible()
}
const focus = async (page: Page) => {
  const read = page.waitForResponse(/next\/api\/state/)
  await page.evaluate(() => dispatchEvent(new Event("focus")))
  await read
}
const visitor = () => {
  service.canWrite = false
  service.login = "visitor"
}
const owner = () => {
  service.canWrite = true
  service.login = "alex"
}
/** Nothing on the page says what the owner saved or typed. */
const unseen = async (page: Page) => {
  await expect(page.getByText("Saved under")).toHaveCount(0)
  await expect(page.getByTestId("your-answer")).toHaveCount(0)
  await expect(page.getByText(PRIVATE)).toHaveCount(0)
  await expect(words(page)).not.toHaveValue(PRIVATE)
  await expect(count(page)).toHaveCount(0)
  await expect(page.getByText("Not answered yet")).toHaveCount(0)
  // Nor that no answer came.
  await expect(page.getByText(/Taken after|No answer came by/)).toHaveCount(0)
}

test("an open tab drops the saved answer as soon as another login reads", async ({ app, page }) => {
  service.answerElsewhere(COLOUR, ["blue"], PRIVATE)
  await view(app, page)
  await expect(page.getByTestId("your-answer")).toContainText(PRIVATE)
  await expect(words(page)).toHaveValue(PRIVATE)
  visitor()
  await focus(page)
  await expect(page.getByTestId("answer-reason")).toHaveText("Only the owner can save answers")
  await unseen(page)
  await expect(page.getByRole("radio", { name: /^Blue/ })).not.toBeChecked()
  owner()
  await focus(page)
  await expect(page.getByTestId("your-answer")).toContainText(PRIVATE)
})

test("a draft is hidden from another login, also after a reload, and is there again for the owner", async ({ app, page }) => {
  await view(app, page)
  await words(page).fill(PRIVATE)
  visitor()
  await focus(page)
  await unseen(page)
  await page.reload()
  await expect(page.getByTestId("answer-reason")).toBeVisible()
  await unseen(page)
  await words(page).fill("A remark of the visitor")
  owner()
  await focus(page)
  await expect(words(page)).toHaveValue(PRIVATE)
})

test("a login that is no longer admitted sees nothing of what was read", async ({ app, page }) => {
  service.answerElsewhere(COLOUR, ["blue"], PRIVATE)
  await view(app, page)
  await expect(page.getByTestId("your-answer")).toContainText(PRIVATE)
  service.unread = 403
  await focus(page)
  await unseen(page)
  service.unread = null
  await focus(page)
  await expect(page.getByTestId("your-answer")).toContainText(PRIVATE)
})

test("the list of the questions says nothing of the owner's answers to another login", async ({ app, page }) => {
  service.answerElsewhere(COLOUR, ["blue"], PRIVATE)
  await app.open("#/questions")
  await expect(page.getByRole("list", { name: "Answered, not closed yet" })).toContainText("Which colour")
  visitor()
  await focus(page)
  await expect(page.getByRole("list", { name: "Answered, not closed yet" })).toHaveCount(0)
  await expect(page.getByText("It is not known which questions are answered.")).toBeVisible()
  await expect(page.getByText("Saved under")).toHaveCount(0)
  await expect(count(page)).toHaveCount(0)
  await expect(page.getByText(/Taken after|No answer came by/)).toHaveCount(0)
})

test("the confirmation of a save that arrives under another login shows nothing", async ({ app, page }) => {
  await view(app, page)
  await words(page).fill(PRIVATE)
  let release!: () => void
  service.gate = new Promise((done) => (release = done))
  await button(page, "Save answer").click()
  await expect.poll(() => service.posts.length).toBe(1)
  visitor()
  await focus(page)
  await unseen(page)
  const reply = page.waitForResponse(/next\/api\/answer/)
  release()
  await reply
  await focus(page)
  await unseen(page)
  owner()
  await focus(page)
  await expect(status(page)).toHaveText(SAVED)
})

test("the order of the projects, its draft and its undo are dropped for another login", async ({ app, page }) => {
  // A third project, so that the saved order, the draft and the order of the plan can all differ.
  app.files["plan.json"] = plan([...items(), item("quarry", "Q-STONE", "open", "STONE")], extra)
  const names = () =>
    page.getByRole("table", { name: "Projects", exact: true }).getByTestId("project-row").evaluateAll((rows) => rows.map((r) => r.getAttribute("data-project")))
  await app.open("#/projects")
  await expect(button(page, "Change order")).toBeEnabled()
  const [a, b, c] = (await names()) as [string, string, string]
  service.saveElsewhere([c, b, a])
  await focus(page)
  await expect.poll(names).toEqual([c, b, a])
  await button(page, "Change order").click()
  await button(page, `Move ${b} up`).click()
  await expect.poll(names).toEqual([b, c, a])
  visitor()
  await focus(page)
  await expect(page.getByTestId("order-reason")).toHaveText("Only the owner can change the order.")
  await expect.poll(names).toEqual([a, b, c])
  await expect(page.getByTestId("move-up")).toHaveCount(0)
  await expect(button(page, "Undo")).toHaveCount(0)
  await expect(page.getByText("your login")).toHaveCount(0)
  owner()
  await focus(page)
  await expect.poll(names).toEqual([b, c, a])
  await expect(button(page, "Save")).toBeEnabled()
})
