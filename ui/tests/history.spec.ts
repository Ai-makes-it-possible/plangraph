/** The past on the page Questions. */
import type { Page } from "@playwright/test"
import { item, plan } from "./support/fixtures.ts"
import { Stub } from "./support/owner.ts"
import { expect, noSidewaysOverflow, test, touchTargets } from "./support/test.ts"

const NOT_HELD = "The plan does not hold what was answered."
const ago = (days: number) => new Date(Date.now() - days * 86_400_000).toISOString()
const owner = { operator: true }
const choices = { options: [{ id: "blue", label: "Blue", consequence: "It reads well." }, { id: "green", label: "Green", consequence: "It matches." }] }
const named = () => [
  item("harbour", "Q-COLOUR", "done", null, [], { ...owner, kind: "question", title: "Which colour for the signs?", choices, done_at: ago(2), answer: { text: "Green, as the sheds are", decision_id: "D-4" } }),
  item("harbour", "T-KEY", "done", null, [], { ...owner, kind: "operator_task", wait: "task", title: "Fit the new key", done_at: ago(20), note: "fitted by the crew" }),
  item("orchard", "T-LADDER", "cancelled", null, [], { ...owner, kind: "operator_task", title: "Mend the ladder", updated_at: ago(40) }),
  item("orchard", "Q-OPEN", "open", null, [], { ...owner, waits_on_operator: true, title: "Which tree first?", choices }),
]
const many = () => Array.from({ length: 540 }, (_, n) => item("quarry", `OLD-${n}`, "done", null, [], { ...owner, kind: "question", title: `Stone ${n}`, done_at: ago(100 + n) }))

test.beforeEach(async ({ app, page }) => {
  const file = [...named(), ...many()]
  app.files = { "plan.json": plan(file), "groups.json": { schema: 1, groups: [] } }
  const service = new Stub()
  service.items = file
  service.answers = { "orchard:Q-OPEN": { options: ["blue"], labels: ["Sky"], text: "the near one", login: "alex", at: ago(1), seq: 7, to: "desk", delivery: "confirmed", item_changed: false } }
  await service.attach(page)
})

const rows = (page: Page) => page.getByRole("list", { name: "History" }).getByTestId("past")
const rowOf = (page: Page, key: string) => page.locator(`[data-testid="past"][data-key="${key}"]`)
const keys = (page: Page) => rows(page).evaluateAll((all) => all.map((row) => row.getAttribute("data-key")))

test("the history lists what was answered, done or cancelled, newest first, in portions", async ({ app, page }) => {
  await app.open("#/questions")
  await page.getByRole("navigation", { name: "Parts" }).getByRole("link", { name: "History" }).click()
  await expect(page).toHaveURL(/#\/questions\/history$/)
  await expect(page.getByTestId("past-count")).toHaveText("544 entries")
  await expect(rows(page)).toHaveCount(50)
  expect((await keys(page)).slice(0, 4)).toEqual(["orchard:Q-OPEN", "harbour:Q-COLOUR", "harbour:T-KEY", "orchard:T-LADDER"])

  const said = rowOf(page, "orchard:Q-OPEN")
  await expect(said).toContainText("Your answer: Sky; the near one")
  await expect(said).toContainText("Options: Blue, Green")
  await expect(said).toContainText("Open")
  const colour = rowOf(page, "harbour:Q-COLOUR")
  await expect(colour).toContainText("Answer: Green, as the sheds are (D-4)")
  await expect(colour).toContainText(/Done \d{4}-\d{2}-\d{2}/)
  expect((await colour.innerText()).match(/Done/g)).toHaveLength(1)
  await expect(colour.getByTestId("project-mark")).toBeVisible()
  await expect(rowOf(page, "harbour:T-KEY")).toContainText("Note of the item: fitted by the crew")
  await expect(rowOf(page, "harbour:T-KEY")).not.toContainText(NOT_HELD)
  await expect(rowOf(page, "orchard:T-LADDER")).toContainText(NOT_HELD)
  await expect(rowOf(page, "orchard:T-LADDER")).toContainText("Cancelled")
  await noSidewaysOverflow(page)
  await touchTargets(page)

  await page.getByRole("button", { name: "Show more" }).click()
  await expect(rows(page)).toHaveCount(100)
})

test("the history is narrowed by project, time and words, and a row opens the question as it was", async ({ app, page }) => {
  await app.open("#/questions/history")
  const projects = page.getByRole("group", { name: "Project" })
  await projects.getByRole("button", { name: /^harbour/ }).click()
  await expect(rows(page)).toHaveCount(2)
  await projects.getByRole("button", { name: /^harbour/ }).click()
  await page.getByLabel("Time").selectOption({ label: "Last 30 days" })
  expect(await keys(page)).toEqual(["orchard:Q-OPEN", "harbour:Q-COLOUR", "harbour:T-KEY"])
  await page.getByRole("searchbox", { name: "Search" }).fill("sheds")
  expect(await keys(page)).toEqual(["harbour:Q-COLOUR"])
  await page.getByRole("searchbox", { name: "Search" }).fill("nothing of the kind")
  await expect(page.getByTestId("past-count")).toHaveText("0 entries")
  await page.getByRole("searchbox", { name: "Search" }).fill("sheds")

  await rowOf(page, "harbour:Q-COLOUR").getByRole("link").press("Enter")
  const view = page.getByTestId("question-view")
  await expect(view).toContainText("This question is closed.")
  await expect(view.getByTestId("past-options")).toContainText("Green")
  await expect(view.getByTestId("past-options")).toContainText("It reads well.")
  await expect(view).toContainText("Answer: Green, as the sheds are (D-4)")
  await noSidewaysOverflow(page)
  await touchTargets(page)
  await page.goBack()
  await expect(page.getByRole("searchbox", { name: "Search" })).toHaveValue("sheds")
  await expect(rowOf(page, "harbour:Q-COLOUR").getByRole("link")).toBeFocused()
})

test("an answer saved on the page is the answer; the plan's stands beside it only when it says something else", async ({ app, page }) => {
  const done = (key: string, answer: string, note: string) => item("harbour", key, "done", null, [], { ...owner, kind: "question", title: key, choices, done_at: ago(1), answer: { text: answer, decision_id: "D-9" }, note })
  const file = [done("SAME", "green.", "Green"), done("OTHER", "blue after all", "asked twice"), done("QUOTED", "„green“.", "«Green»")]
  app.files = { "plan.json": plan(file), "groups.json": { schema: 1, groups: [] } }
  const service = new Stub()
  service.items = file
  const green = { options: ["green"], labels: ["Green"], text: "", login: "alex", at: ago(2), seq: 3, to: "desk", delivery: "confirmed" as const, item_changed: false }
  service.answers = { "harbour:SAME": green, "harbour:OTHER": { ...green, seq: 4 }, "harbour:QUOTED": { ...green, seq: 5 } }
  await service.attach(page)
  await app.open("#/questions/history")
  await expect(rowOf(page, "harbour:SAME")).toContainText("Your answer: Green")
  await expect(rowOf(page, "harbour:SAME")).not.toContainText(/The plan holds|Answer:|Note of the item/)
  await expect(rowOf(page, "harbour:QUOTED")).toContainText("Your answer: Green")
  await expect(rowOf(page, "harbour:QUOTED")).not.toContainText(/The plan holds|Answer:|Note of the item/)
  await expect(rowOf(page, "harbour:OTHER")).toContainText("Your answer: Green")
  await expect(rowOf(page, "harbour:OTHER")).toContainText("The plan holds: blue after all (D-9)")
  await expect(rowOf(page, "harbour:OTHER")).toContainText("Note of the item: asked twice")
  await expect(rowOf(page, "harbour:OTHER")).not.toContainText("Answer: blue")
  const view = page.getByTestId("question-view")
  await rowOf(page, "harbour:OTHER").getByRole("link").click()
  await expect(view).toContainText("The plan holds: blue after all (D-9)")
  await expect(view).not.toContainText("Answer: blue")
  await app.open("#/questions/harbour:SAME")
  await expect(view).toContainText("Your answer: Green")
  await expect(view).not.toContainText(/The plan holds|Answer: green|Note of the item/)
})
