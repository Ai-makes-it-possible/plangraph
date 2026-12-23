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
const full = (page: Page) => page.locator("details")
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

test("every choice is taken back, also one that reads the same; a change of the title opens nothing", async ({ app, page }) => {
  await open(app, page)
  await radio(page, "Blue").click()
  await words(page).fill("a dark one")
  reword()
  await button(page, "Save answer").click()
  await expect(status(page)).toHaveText(SENTENCE)
  await expect(radio(page, "Blue")).not.toBeChecked()
  await expect(words(page)).toHaveValue("a dark one")
  // The description is the same, so it stands open above the answers as before.
  await expect(full(page)).toHaveCount(0)
  await expect(page.getByTestId("question-text")).toBeVisible()
})

test("a change of the description alone opens the full description until the next save", async ({ app, page }) => {
  await open(app, page)
  await radio(page, "Blue").click()
  await expect(full(page)).toHaveCount(0)
  const item = colour(service.items)
  item.description = `The harbour board asks for dark colours.\n\n${item.description}`
  await button(page, "Save answer").click()
  await expect(status(page)).toHaveText(SENTENCE)
  await expect(full(page)).toHaveAttribute("open")
  await expect(page.getByText("The harbour board asks for dark colours.")).toBeVisible()
  await expect(radio(page, "Blue")).not.toBeChecked()
  await noSidewaysOverflow(page)
  await touchTargets(page)
  await radio(page, "Blue").click()
  await expect(status(page)).toHaveText(SENTENCE)
  await button(page, "Save answer").click()
  await expect(status(page)).toContainText("Saved under your login")
  await expect(status(page)).not.toContainText(SENTENCE)
  // Answered, so the text is folded.
  await expect(full(page)).not.toHaveAttribute("open")
  await expect(page.getByTestId("question-text")).toHaveCount(0)
})

test("a removed description is said to be removed, also after a reload", async ({ app, page }) => {
  await open(app, page)
  await words(page).fill("a dark one")
  colour(service.items).description = ""
  await button(page, "Save answer").click()
  await expect(status(page)).toHaveText(SENTENCE)
  await expect(full(page)).toHaveAttribute("open")
  await expect(full(page)).toContainText("The description was removed.")
  await page.reload()
  await expect(full(page)).toContainText("The description was removed.")
})

test("a description that never had text of its own is not said to be removed", async ({ app, page }) => {
  const item = colour(service.items)
  item.description = "Decision parts:\nLive: no"
  app.files["plan.json"] = plan(structuredClone(service.items), extra)
  await open(app, page)
  await words(page).fill("a dark one")
  item.description = "Decision parts:\nRef: D-12\nLive: no"
  await button(page, "Save answer").click()
  await expect(status(page)).toHaveText(SENTENCE)
  await expect(page.getByText("The description was removed.")).toHaveCount(0)
  await expect(full(page)).toHaveCount(0)
})

test("after a second change, a description that the first one brought is said to be removed", async ({ app, page }) => {
  const item = colour(service.items)
  item.description = "Decision parts:\nLive: no"
  app.files["plan.json"] = plan(structuredClone(service.items), extra)
  await open(app, page)
  await words(page).fill("a dark one")
  item.description = "The board asks for dark colours.\n\nDecision parts:\nLive: no"
  await button(page, "Save answer").click()
  await expect(full(page)).toContainText("The board asks for dark colours.")
  item.description = "Decision parts:\nLive: no"
  await button(page, "Save answer").click()
  await expect(full(page)).toContainText("The description was removed.")
  await expect(full(page)).toHaveAttribute("open")
})

test("a later change never takes the removed description away, and a new text stands in its place", async ({ app, page }) => {
  await open(app, page)
  await words(page).fill("a dark one")
  const item = colour(service.items)
  const save = () => button(page, "Save answer").click()
  item.description = "Decision parts:\nLive: no"
  await save()
  await expect(full(page)).toContainText("The description was removed.")
  item.description = "Decision parts:\nRef: D-12\nLive: no"
  await save()
  await expect(page.getByTestId("references")).toContainText("D-12")
  await expect(full(page)).toContainText("The description was removed.")
  await expect(full(page)).toHaveAttribute("open")
  item.description = "The board has met again.\n\nDecision parts:\nLive: no"
  await save()
  await expect(full(page)).toContainText("The board has met again.")
  await expect(full(page)).not.toContainText("The description was removed.")
  await expect(full(page)).toHaveAttribute("open")
})

test("options that may no longer be chosen together are all taken back", async ({ app, page }) => {
  await app.open("#/questions/harbour:Q-DAYS")
  await page.getByRole("checkbox", { name: /^Monday/ }).click()
  await page.getByRole("checkbox", { name: /^Friday/ }).click()
  await words(page).fill("early only")
  const item = service.items.find((i) => i.key === "harbour:Q-DAYS")!
  item.description = String(item.description).replace("Several answers: yes\n", "")
  await button(page, "Save answer").click()
  await expect(status(page)).toHaveText(SENTENCE)
  await expect(page.getByRole("radio")).toHaveCount(3)
  await expect(page.locator("input:checked")).toHaveCount(0)
  await expect(words(page)).toHaveValue("early only")
  await radio(page, "Friday").click()
  await button(page, "Save answer").click()
  await expect(status(page)).toContainText("Saved under your login")
  expect(service.posts[1]!.body).toMatchObject({ options: ["fri"], text: "early only" })
})

test("the sentence and the open description last over a reload, until the save is confirmed", async ({ app, page }) => {
  await open(app, page)
  await words(page).fill("a dark one")
  const item = colour(service.items)
  item.description = `The harbour board asks for dark colours.\n\n${item.description}`
  await button(page, "Save answer").click()
  await expect(status(page)).toHaveText(SENTENCE)
  await page.reload()
  await expect(status(page)).toHaveText(SENTENCE)
  await expect(full(page)).toHaveAttribute("open")
  await radio(page, "Green").click()
  await page.reload()
  await expect(status(page)).toHaveText(SENTENCE)
  await expect(radio(page, "Green")).toBeChecked()
  await expect(full(page)).toHaveAttribute("open")
  // A save that does not get through leaves both.
  service.fail = ["refuse"]
  await button(page, "Save answer").click()
  await expect(status(page)).toContainText("Not saved")
  await expect(status(page)).toContainText(SENTENCE)
  await button(page, "Try again").click()
  await expect(status(page)).toContainText("Saved under your login")
  await page.reload()
  await expect(status(page)).toContainText("Saved under your login")
  await expect(status(page)).not.toContainText(SENTENCE)
  await expect(full(page)).not.toHaveAttribute("open")
})

test("a dropped draft takes the sentence with it", async ({ app, page }) => {
  await open(app, page)
  await words(page).fill("a dark one")
  reword()
  await button(page, "Save answer").click()
  await expect(status(page)).toHaveText(SENTENCE)
  service.answerElsewhere(COLOUR, ["blue"])
  await button(page, "Save answer").click()
  await button(page, "Keep that answer").click()
  await expect(status(page)).toContainText("Saved under your login")
  await expect(status(page)).not.toContainText(SENTENCE)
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

const CHANGED = "The question was changed after your answer."
const yours = (page: Page) => page.getByTestId("your-answer")
/** The keeper gives the option "green" another meaning under the same id. */
function relabel() {
  const item = colour(service.items)
  ;(item.choices as Choices).options[1]!.label = "Bright red"
  return item
}

test("a saved choice is not given the words its option has since: it is named by its id", async ({ app, page }) => {
  service.answerElsewhere(COLOUR, ["green"])
  relabel()
  app.files["plan.json"] = plan(structuredClone(service.items), extra)
  await open(app, page)
  await expect(yours(page)).toHaveText("Your answer: green")
  await expect(page.getByTestId("changed")).toHaveText(`${CHANGED} You can answer it again below.`)
  await expect(page.locator("input:checked")).toHaveCount(0)
  await page.getByRole("link", { name: "All questions" }).click()
  await expect(page.getByRole("list", { name: "Answered, not closed yet" })).toContainText(CHANGED)
})

test("a closed question that changed after the answer offers no second answer", async ({ app, page }) => {
  service.answerElsewhere(COLOUR, ["green"])
  relabel().state = "done"
  app.files["plan.json"] = plan(structuredClone(service.items), extra)
  await open(app, page)
  await expect(yours(page)).toHaveText("Your answer: green")
  await expect(page.getByTestId("changed")).toHaveText(CHANGED)
})

test("after a save is refused for a change, the answer saved before is named by its id, also while the state cannot be read", async ({ app, page }) => {
  await open(app, page)
  await radio(page, "Green").click()
  await button(page, "Save answer").click()
  await expect(yours(page)).toHaveText("Your answer: Green")
  relabel()
  service.unread = 500
  await words(page).fill("a dark one")
  await button(page, "Save answer").click()
  await expect(status(page)).toContainText(SENTENCE)
  await expect(radio(page, "Bright red")).toBeVisible()
  await expect(yours(page)).toHaveText("Your answer: green")
  await expect(page.getByTestId("changed")).toContainText(CHANGED)
})

test("a newer answer that the question has changed since is named by its id", async ({ app, page }) => {
  await open(app, page)
  await words(page).fill("a dark one")
  service.answerElsewhere(COLOUR, ["green"])
  relabel()
  await button(page, "Save answer").click()
  await expect(status(page)).toContainText("A newer answer is saved.")
  await page.evaluate(() => dispatchEvent(new Event("focus")))
  await expect(status(page)).toContainText(`: green. ${CHANGED} Replace it with yours?`)
  await expect(yours(page)).toHaveCount(0)
})

test("a second change of the text stands open too: it is not folded while the change is not saved", async ({ app, page }) => {
  await open(app, page)
  await words(page).fill("a dark one")
  const item = colour(service.items)
  const first = item.description
  item.description = `The board asks for dark colours.\n\n${first}`
  await button(page, "Save answer").click()
  await expect(status(page)).toHaveText(SENTENCE)
  await full(page).locator("summary").click()
  await expect(full(page)).toHaveAttribute("open")
  await full(page).locator("summary").press("Enter")
  await expect(full(page)).toHaveAttribute("open")
  item.description = `The board asks for light colours.\n\n${first}`
  await button(page, "Save answer").click()
  await expect(page.getByText("The board asks for light colours.")).toBeVisible()
  await button(page, "Save answer").click()
  await expect(status(page)).toContainText("Saved under your login")
  // Saved against what was open: folded again, and it folds by hand.
  await expect(full(page)).not.toHaveAttribute("open")
  await full(page).locator("summary").click()
  await expect(full(page)).toHaveAttribute("open")
  await full(page).locator("summary").click()
  await expect(full(page)).not.toHaveAttribute("open")
})

/** An item that is not asked, with a text of its own; it is folded. */
const later = (items: FixtureItem[]) => items.find((i) => i.key === "harbour:T-KEY")!
const KEY = "#/questions/harbour:T-KEY"

test("a text that changed under a draft before a reload is open before it can be saved against", async ({ app, page }) => {
  later(service.items).description = "Take the old key."
  app.files["plan.json"] = plan(structuredClone(service.items), extra)
  await app.open(KEY)
  await words(page).fill("tomorrow")
  await expect(full(page)).not.toHaveAttribute("open")
  later(service.items).description = "Take both keys."
  app.files["plan.json"] = plan(structuredClone(service.items), extra)
  await page.reload()
  await expect(words(page)).toHaveValue("tomorrow")
  await expect(full(page)).toHaveAttribute("open")
  await expect(page.getByText("Take both keys.")).toBeVisible()
})

test("an item that is not asked and changed after the answer has its text open", async ({ app, page }) => {
  later(service.items).description = "Take the old key."
  service.answerElsewhere("harbour:T-KEY", [], "tomorrow")
  later(service.items).description = "Take both keys."
  app.files["plan.json"] = plan(structuredClone(service.items), extra)
  await app.open(KEY)
  await expect(page.getByTestId("changed")).toContainText(CHANGED)
  await expect(full(page)).toHaveAttribute("open")
  await expect(page.getByText("Take both keys.")).toBeVisible()
})
