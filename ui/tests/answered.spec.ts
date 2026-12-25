/** What the owner answered is always there and in the words that were shown. */
import { readFileSync } from "node:fs"
import type { Page } from "@playwright/test"
import { plan, type FixtureItem } from "./support/fixtures.ts"
import { Stub } from "./support/owner.ts"
import { extra, items } from "./support/questions.ts"
import { expect, noSidewaysOverflow, test, touchTargets } from "./support/test.ts"

const COLOUR = "harbour:Q-COLOUR"
const WAS_CHANGED = "The question was changed after your answer."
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

const button = (page: Page, name: string) => page.getByRole("button", { name, exact: true })
const radio = (page: Page, name: string) => page.getByRole("radio", { name: new RegExp(`^${name}`) })
const words = (page: Page) => page.getByLabel("In your own words")
const status = (page: Page) => page.getByTestId("answer-status")
const yours = (page: Page) => page.getByTestId("your-answer")
const held = (key: string) => service.items.find((i) => i.key === key)!
const open = async (app: { open: (hash: string) => Promise<void> }, page: Page, key = COLOUR) => {
  await app.open(`#/questions/${key}`)
  await expect(page.getByTestId("question-view")).toBeVisible()
}
/** The keeper gives "green" this label. */
const relabel = (label: string) => {
  ;(held(COLOUR).choices as { options: { label: string }[] }).options[1]!.label = label
}
/** The plan file catches up with the keeper, and the page is loaded again. */
const reload = async (app: { files: Record<string, unknown> }, page: Page) => {
  app.files["plan.json"] = plan(structuredClone(service.items), extra)
  await page.reload()
  await expect(page.getByTestId("question-view")).toBeVisible()
}

test("what was chosen is shown in the words it had, also when the option is renamed and renamed back", async ({ app, page }) => {
  await open(app, page)
  await radio(page, "Green").click()
  await button(page, "Save answer").click()
  await expect(yours(page)).toHaveText("Your answer: Green")
  relabel("Bright red")
  await reload(app, page)
  await expect(yours(page)).toHaveText("Your answer: Green")
  await expect(page.getByTestId("changed")).toContainText(WAS_CHANGED)
  await expect(page.locator("input:checked")).toHaveCount(0)
  relabel("Green")
  await reload(app, page)
  await expect(yours(page)).toHaveText("Your answer: Green")
  await expect(page.getByTestId("changed")).toHaveCount(0)
  await expect(radio(page, "Green")).toBeChecked()
})

test("words that the page's older file does not have are shown all the same, and no other option is marked as chosen", async ({ app, page }) => {
  relabel("Bright red")
  service.answerElsewhere(COLOUR, ["green"])
  await open(app, page)
  await expect(yours(page)).toHaveText("Your answer: Bright red")
  await expect(page.locator("input:checked")).toHaveCount(0)
})

test("the 409 brings the words of the newer answer and says that the question changed, without another read", async ({ app, page }) => {
  await open(app, page)
  await words(page).fill("a dark one")
  service.answerElsewhere(COLOUR, ["green"])
  relabel("Bright red")
  service.unread = 500
  await button(page, "Save answer").click()
  await expect(status(page)).toContainText(`: Green. ${WAS_CHANGED} Replace it with yours?`)
})

test("an answer without stored words is named by its id", async ({ app, page }) => {
  service.answerElsewhere(COLOUR, ["green"]).labels = []
  await open(app, page)
  await expect(yours(page)).toHaveText("Your answer: green")
  await expect(page.getByTestId("changed")).toHaveCount(0)
})

test("with a service of before the words, saving and the 409 work and choices are named by id", async ({ app, page }) => {
  service.older = true
  await open(app, page)
  await radio(page, "Green").click()
  await button(page, "Save answer").click()
  await expect(status(page)).toContainText("Saved under your login")
  await expect(yours(page)).toHaveText("Your answer: green")
  service.answerElsewhere(COLOUR, ["blue"])
  await words(page).fill("a dark one")
  await button(page, "Save answer").click()
  await expect(status(page)).toContainText(": blue. We could not check whether the question changed since. Replace it with yours?")
  await button(page, "Replace it").click()
  await expect(yours(page)).toHaveText("Your answer: green; a dark one")
})

const answered = (page: Page) => page.getByRole("list", { name: "Answered" })
const rowOf = (page: Page, key: string) => answered(page).locator(`[data-testid="question"][data-key="${key}"]`)

test("every item with a saved answer stands under Answered, whoever it belongs to and whether done or cancelled", async ({ app, page }) => {
  held("harbour:T-KEY").state = "cancelled"
  held("harbour:Q-DAYS").state = "done"
  app.files["plan.json"] = plan(structuredClone(service.items), extra)
  service.answerElsewhere("harbour:PAINT", [], "green is fine")
  service.answerElsewhere("harbour:T-KEY", [], "tomorrow")
  service.answerElsewhere("harbour:Q-DAYS", ["mon"])
  await app.open("#/questions")
  await expect(page.getByRole("heading", { name: "Answered (3)" })).toBeVisible()
  for (const key of ["harbour:PAINT", "harbour:T-KEY", "harbour:Q-DAYS"]) await expect(rowOf(page, key)).toBeVisible()
  await expect(rowOf(page, "harbour:Q-DAYS")).not.toContainText("It holds up")
  await expect(rowOf(page, "harbour:PAINT")).not.toContainText("If you do not answer")
  await noSidewaysOverflow(page)
  await touchTargets(page)
  await rowOf(page, "harbour:Q-DAYS").getByRole("link").click()
  await expect(yours(page)).toHaveText("Your answer: Monday")
  await expect(page.getByText("This question is closed.")).toBeVisible()
  await expect(page.getByTestId("blocks")).toHaveCount(0)
})

test("an answer whose item the plan does not hold is listed under its key", async ({ app, page }) => {
  service.answerElsewhere("harbour:GONE", ["yes"]).labels = ["Yes, today"]
  await app.open("#/questions")
  await rowOf(page, "harbour:GONE").getByRole("link").click()
  await expect(page.getByText("There is no item harbour:GONE in the plan.")).toBeVisible()
  await expect(yours(page)).toHaveText("Your answer: Yes, today")
})

test("the details of an answered item link to the answer", async ({ app, page }) => {
  service.answerElsewhere("harbour:PAINT", [], "green is fine")
  await app.open("#/project/harbour?open=other&phase=SIGNS&item=PAINT")
  const link = page.getByTestId("details").getByRole("link", { name: "your answer" })
  await expect(link).toBeVisible()
  await touchTargets(page)
  await link.click()
  await expect(yours(page)).toHaveText("Your answer: green is fine")
})

test("after a 409 a failed read of the state does not take Save away; a refused login does", async ({ app, page }) => {
  await open(app, page)
  await words(page).fill("a dark one")
  relabel("Bright red")
  service.unread = 500
  await button(page, "Save answer").click()
  await expect(status(page)).toContainText(SENTENCE)
  await expect.poll(() => service.reads).toBeGreaterThan(1)
  await radio(page, "Bright red").click()
  await expect(button(page, "Save answer")).toBeEnabled()
  await expect(page.getByText("Saving is not reachable now")).toHaveCount(0)

  service.unread = 403
  relabel("Dark red")
  await button(page, "Save answer").click()
  await expect(button(page, "Save answer")).toHaveCount(0)
})

test("a draft whose text is another or gone after a reload says so", async ({ app, page }) => {
  held("harbour:T-KEY").description = "Take the old key."
  app.files["plan.json"] = plan(structuredClone(service.items), extra)
  await open(app, page, "harbour:T-KEY")
  await words(page).fill("tomorrow")
  await expect(status(page)).not.toContainText(SENTENCE)
  held("harbour:T-KEY").description = "Take both keys."
  await reload(app, page)
  await expect(status(page)).toContainText(SENTENCE)
  held("harbour:T-KEY").description = ""
  await reload(app, page)
  await expect(status(page)).toContainText(SENTENCE)
  await expect(page.locator("details")).toHaveAttribute("open")
  await expect(page.getByText("The description was removed.")).toBeVisible()
  await expect(words(page)).toHaveValue("tomorrow")
})

const table = JSON.parse(readFileSync(new URL("../../rust/plangraph-cli/tests/owner_web/replies.json", import.meta.url), "utf8")) as {
  item_changed: { item: FixtureItem; cases: { case: string; change: Partial<FixtureItem> | null; item_changed: boolean }[] }
}

test("the stub says item_changed by the cases the service is held to", () => {
  const { item, cases } = table.item_changed
  for (const each of cases) {
    const stub = new Stub()
    stub.items = [structuredClone(item)]
    stub.answerElsewhere(item.key, ["a"])
    if (each.change) Object.assign(stub.items[0]!, each.change)
    else stub.items = []
    expect(stub.changed(item.key), each.case).toBe(each.item_changed)
  }
})
