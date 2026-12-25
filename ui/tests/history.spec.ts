/** The past on the page Questions. */
import type { Page } from "@playwright/test"
import { item, plan } from "./support/fixtures.ts"
import { Stub } from "./support/owner.ts"
import { expect, noSidewaysOverflow, test, touchTargets, type App } from "./support/test.ts"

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

test("a refused history read ends the viewer and drops its data", async ({ app, page }) => {
  await page.route("**/next/api/history", async (route) => {
    await page.route("**/plan.json", (file) => file.fulfill({ status: 403 }))
    await route.fulfill({ status: 403 })
  })
  await app.open("#/questions/history")
  await expect(page.getByText("plan.json could not be read.")).toBeVisible()
  await expect(page.getByRole("button", { name: "Signed in as alex" })).toHaveCount(0)
  await expect(rows(page)).toHaveCount(0)
})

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
  const file = [done("SAME", "green", "green"), done("OTHER", "blue after all", "asked twice"), done("WORDS", "Green.", "asked once")]
  app.files = { "plan.json": plan(file), "groups.json": { schema: 1, groups: [] } }
  const service = new Stub()
  service.items = file
  const green = { options: ["green"], labels: ["Green"], text: "", login: "alex", at: ago(2), seq: 3, to: "desk", delivery: "confirmed" as const, item_changed: false }
  service.answers = { "harbour:SAME": green, "harbour:OTHER": { ...green, seq: 4 }, "harbour:WORDS": { ...green, seq: 5 } }
  await service.attach(page)
  await app.open("#/questions/history")
  await expect(rowOf(page, "harbour:SAME")).toContainText("Your answer: Green")
  await expect(rowOf(page, "harbour:SAME")).not.toContainText(/The plan holds:|Answer:|Note of the item/)
  // Only the words repeat: the decision's number stays.
  await expect(rowOf(page, "harbour:SAME")).toContainText("The plan holds the same (D-9)")
  await expect(rowOf(page, "harbour:WORDS")).toContainText("The plan holds: Green. (D-9)")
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
  await expect(view).toContainText("The plan holds the same (D-9)")
  await expect(view).not.toContainText(/The plan holds:|Answer: green|Note of the item/)
})

test("with the same option only the repeated words go; who recorded it, when and as what stay", async ({ app, page }) => {
  const file = [item("harbour", "SAME", "done", null, [], { ...owner, kind: "question", title: "SAME", choices, done_at: ago(1), answer: { text: "green", decision_id: "D-9" } })]
  app.files = { "plan.json": plan(file), "groups.json": { schema: 1, groups: [] } }
  const service = new Stub()
  service.items = file
  service.answers = { "harbour:SAME": { options: ["green"], labels: ["Green"], text: "", login: "alex", at: ago(2), seq: 3, to: "desk", delivery: "confirmed", item_changed: false } }
  service.history = { "harbour:SAME": { answered: { at: "2029-03-04T09:00:00Z", by: "desk" } } }
  await service.attach(page)
  await app.open("#/questions/history")
  const line = "The plan holds the same (D-9), recorded by desk, 2029-03-04 09:00 UTC"
  await expect(rowOf(page, "harbour:SAME")).toContainText(line)
  await app.open("#/questions/harbour:SAME")
  await expect(page.getByTestId("question-view")).toContainText(line)
})

test("while the service still reads the past the page says so and then shows it", async ({ app, page }) => {
  const file = named()
  app.files = { "plan.json": plan(file), "groups.json": { schema: 1, groups: [] } }
  const service = new Stub()
  service.items = file
  service.history = { "harbour:Q-COLOUR": { answered: { at: "2029-03-04T09:00:00Z", by: "desk" } } }
  service.historyLoading = 2
  await service.attach(page)
  await app.open("#/questions/history")
  await expect(page.getByTestId("past-loading")).toHaveText("Older entries are still loading.")
  // What the data file holds is there meanwhile.
  await expect(rowOf(page, "harbour:Q-COLOUR")).toBeVisible()
  await expect(rowOf(page, "harbour:Q-COLOUR")).toContainText("recorded by desk", { timeout: 10_000 })
  await expect(page.getByTestId("past-loading")).toHaveCount(0)
})

/** The service holds the record of the one answer of the data file. */
async function recording(page: Page, app: App, over: Partial<Stub>) {
  const file = named()
  app.files = { "plan.json": plan(file), "groups.json": { schema: 1, groups: [] } }
  const service = new Stub()
  service.items = file
  service.history = { "harbour:Q-COLOUR": { answered: { at: "2029-03-04T09:00:00Z", by: "desk" } } }
  Object.assign(service, over)
  await service.attach(page)
  // How many answers to the history the page has had; the service counts an ask before it answers.
  await page.addInitScript(() => {
    const ask = window.fetch
    const had = window as unknown as { past: number }
    had.past = 0
    window.fetch = async (input, init) => {
      const answer = await ask(input, init)
      if (String(input).endsWith("/history")) had.past++
      return answer
    }
  })
  return service
}

/** Waits until the page has had that many answers: only then has it started the pause after the last. */
const has = (page: Page, answers: number) => expect.poll(() => page.evaluate(() => (window as unknown as { past: number }).past)).toBe(answers)

test("older entries that are not from this moment say as of when they are", async ({ app, page }) => {
  const service = await recording(page, app, { historyReadAt: "2029-03-04T10:30:00Z" })
  await page.clock.install({ time: new Date("2029-03-04T10:40:00Z") })
  await app.open("#/questions/history")
  await expect(rowOf(page, "harbour:Q-COLOUR")).toContainText("recorded by desk")
  await expect(page.getByTestId("past-as-of")).toHaveText("Older entries as of 2029-03-04 10:30 UTC.")
  await noSidewaysOverflow(page)
  service.historyReadAt = "2029-03-04T10:39:50Z"
  await page.reload()
  await expect(rowOf(page, "harbour:Q-COLOUR")).toContainText("recorded by desk")
  await expect(page.getByTestId("past-as-of")).toHaveCount(0)
})

test("a reading that fails ends the loading, is said, and is tried again after the pause", async ({ app, page }) => {
  const service = await recording(page, app, { historyLoading: 1, historyBroken: 1 })
  await page.clock.install()
  await app.open("#/questions/history")
  await expect(page.getByTestId("past-loading")).toBeVisible()
  await expect.poll(async () => (await page.clock.runFor(500), service.historyReads)).toBe(2)
  await expect(page.getByTestId("past-failed")).toHaveText("Older entries could not be read now.")
  await expect(page.getByTestId("past-loading")).toHaveCount(0)
  await page.clock.runFor(20_000)
  expect(service.historyReads).toBe(2)
  await page.clock.runFor(11_000)
  await expect(rowOf(page, "harbour:Q-COLOUR")).toContainText("recorded by desk")
  await expect(page.getByTestId("past-failed")).toHaveCount(0)
})

test("entries the service holds from before a failed reading say at once as of when they are", async ({ app, page }) => {
  const service = await recording(page, app, { historyStale: 1, historyReadAt: "2029-03-04T10:39:50Z" })
  await page.clock.install({ time: new Date("2029-03-04T10:40:00Z") })
  await app.open("#/questions/history")
  await expect(rowOf(page, "harbour:Q-COLOUR")).toContainText("recorded by desk")
  await expect(page.getByTestId("past-failed")).toHaveText("Older entries could not be read now.")
  await expect(page.getByTestId("past-as-of")).toHaveText("Older entries as of 2029-03-04 10:39 UTC.")
  await noSidewaysOverflow(page)
  await page.clock.runFor(31_000)
  await expect(page.getByTestId("past-failed")).toHaveCount(0)
  expect(service.historyReads).toBe(2)
})

test("one missing answer while the past is loading is tried again after the pause", async ({ app, page }) => {
  const service = await recording(page, app, { historyLoading: 1, historyMissing: 1, historySlow: 2000 })
  await page.clock.install()
  await app.open("#/questions/history")
  await expect(page.getByTestId("past-loading")).toBeVisible()
  await expect.poll(async () => (await page.clock.runFor(500), service.historyReads)).toBe(2)
  await has(page, 2)
  await page.clock.runFor(31_000)
  await expect(rowOf(page, "harbour:Q-COLOUR")).toContainText("recorded by desk")
  await expect(page.getByTestId("past-loading")).toHaveCount(0)
})

test("a service that stays missing ends the loading line and is said not to be readable", async ({ app, page }) => {
  const service = await recording(page, app, { historyLoading: 1, historyMissing: 2, historySlow: 2000 })
  await page.clock.install()
  await app.open("#/questions/history")
  await expect(page.getByTestId("past-loading")).toBeVisible()
  await expect.poll(async () => (await page.clock.runFor(500), service.historyReads)).toBe(2)
  await has(page, 2)
  await page.clock.runFor(31_000)
  await expect(page.getByTestId("past-failed")).toHaveText("Older entries could not be read now.")
  await expect(page.getByTestId("past-loading")).toHaveCount(0)
  await page.clock.runFor(31_000)
  await expect(rowOf(page, "harbour:Q-COLOUR")).toContainText("recorded by desk")
})

test("a history that is not passed on yet is asked twice and said not to be switched on", async ({ app, page }) => {
  const service = await recording(page, app, { historyMissing: 100, historySlow: 2000 })
  await page.clock.install()
  await app.open("#/questions/history")
  await expect(rowOf(page, "harbour:Q-COLOUR")).toBeVisible()
  await has(page, 1)
  await page.clock.runFor(31_000)
  await has(page, 2)
  await page.clock.runFor(95_000)
  expect(service.historyReads).toBe(2)
  await expect(page.getByTestId("past-loading")).toHaveCount(0)
  await expect(page.getByTestId("past-failed")).toHaveText("Older entries are not switched on yet.")
  await expect(rowOf(page, "harbour:Q-COLOUR")).not.toContainText("recorded by desk")
})

test("the service gives the times that the data file does not hold, and who recorded an answer", async ({ app, page }) => {
  const file = named()
  app.files = { "plan.json": plan(file), "groups.json": { schema: 1, groups: [] } }
  const service = new Stub()
  service.items = file
  service.history = {
    "harbour:Q-COLOUR": { answered: { at: "2029-03-04T09:00:00Z", by: "desk" } },
    "orchard:T-LADDER": { cancelled: { at: "2029-03-05T09:00:00Z" } },
  }
  await service.attach(page)
  await app.open("#/questions/history")
  await expect(rowOf(page, "harbour:Q-COLOUR")).toContainText("Answered 2029-03-04")
  await expect(rowOf(page, "harbour:Q-COLOUR")).toContainText("recorded by desk")
  await expect(rowOf(page, "orchard:T-LADDER")).toContainText("Cancelled 2029-03-05")
  await expect(rowOf(page, "harbour:Q-COLOUR")).toContainText(/Asked \d{4}-\d{2}-\d{2}/)
  await noSidewaysOverflow(page)
  await rowOf(page, "harbour:Q-COLOUR").getByRole("link").click()
  await expect(page.getByTestId("past-when")).toContainText("Answered 2029-03-04")
})
