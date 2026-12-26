/** Six options at once, and the two ways out of a question that are no answer. */
import type { Page } from "@playwright/test"
import { plan, type FixtureItem } from "./support/fixtures.ts"
import { Stub } from "./support/owner.ts"
import { extra, items } from "./support/questions.ts"
import { expect, noSidewaysOverflow, test, touchTargets } from "./support/test.ts"

const COLOUR = "harbour:Q-COLOUR"
const LONG = "a long way of saying what this choice would mean for the harbour and its signs"
const SIX = [1, 2, 3, 4, 5, 6].map((n) => ({ id: `way-${n}`, label: `Way ${n}: ${LONG}`, consequence: `${LONG}; ${LONG}.` }))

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
const row = (page: Page, key: string) => page.locator(`[data-testid="question"][data-key="${key}"]`)
const dayField = (page: Page) => page.getByLabel("Later, remind me on")
const count = (page: Page) => page.getByTestId("waiting-count")
/**
 * Leaves for the list and waits until it stands: the app reads the address when it hears of the
 * change, so one that is set back before that leaves the form as it was.
 */
const toList = async (app: { open: (hash: string) => Promise<void> }, page: Page) => {
  await app.open("#/questions")
  await expect(page.getByRole("heading", { level: 1, name: "Questions" })).toBeVisible()
}
const open = async (app: { open: (hash: string) => Promise<void> }, page: Page) => {
  await app.open(`#/questions/${COLOUR}`)
  await expect(page.getByTestId("question-view")).toBeVisible()
}

test("six long options are chosen together and saved, without sideways scrolling", async ({ app, page }) => {
  const item = file.find((i) => i.key === COLOUR)!
  item.choices = { ...(item.choices as object), options: SIX, default: null, multiple: undefined }
  item.description = `${item.description}\nSeveral answers: yes`
  app.files["plan.json"] = plan(file, extra)
  service.items = structuredClone(file)
  await open(app, page)
  for (const { id } of SIX) await page.getByRole("checkbox", { name: new RegExp(`^Way ${id.slice(4)}:`) }).check()
  await noSidewaysOverflow(page)
  await touchTargets(page)
  await button(page, "Save answer").click()
  await expect(page.getByTestId("your-answer")).toContainText("Way 6:")
  expect(service.posts.at(-1)!.body.options).toEqual(SIX.map((o) => o.id))
  await noSidewaysOverflow(page)
})

test("a reminder is no answer: it leaves the list until its day and can be taken back", async ({ app, page }) => {
  await app.open("#/questions")
  const before = await count(page).textContent()
  await open(app, page)
  await expect(button(page, "Set reminder")).toBeDisabled()
  await dayField(page).fill("2099-05-04")
  // Its deadline is long over: said beside the choice before it is saved.
  await expect(page.getByTestId("deadline-before")).toContainText("The deadline is 2020-01-01, before that day.")
  await button(page, "Set reminder").click()
  await expect(page.getByTestId("not-yet-status")).toHaveText("Saved")
  await expect(page.getByTestId("reminder")).toHaveText("Reminder set for 2099-05-04.")
  await noSidewaysOverflow(page)
  await touchTargets(page)
  expect(service.answers).toEqual({})
  await app.open("#/questions")
  await expect(count(page)).not.toHaveText(before!)
  // The part it is in stands open on the way back from it.
  await expect(button(page, "Later (1)")).toHaveAttribute("aria-expanded", "true")
  await expect(row(page, COLOUR)).toContainText("Remind me on 2099-05-04")
  await expect(page.getByRole("list", { name: "Waiting for your answer" }).locator(`[data-key="${COLOUR}"]`)).toHaveCount(0)
  await row(page, COLOUR).getByRole("link").click()
  await button(page, "Take it back").click()
  await expect(page.getByTestId("reminder")).toHaveCount(0)
  await app.open("#/questions")
  await expect(count(page)).toHaveText(before!)
  expect(service.posts.map((p) => [p.path, p.body.day])).toEqual([["later", "2099-05-04"], ["later", ""]])
})

test("on its day the question is back", async ({ app, page }) => {
  service.later[COLOUR] = { day: "2020-05-04", seq: 7 }
  await app.open("#/questions")
  await expect(row(page, COLOUR)).toBeVisible()
  await expect(button(page, "Later (1)")).toHaveCount(0)
})

test("a request for information is shown with its time until the text changes", async ({ app, page }) => {
  await open(app, page)
  await expect(button(page, "Ask")).toBeDisabled()
  await page.getByLabel("I need more information:").fill("Which of the two signs?")
  await button(page, "Ask").click()
  await expect(page.getByTestId("asked")).toHaveText("You asked for more information on 2030-01-02 10:00 UTC: Which of the two signs?")
  await noSidewaysOverflow(page)
  expect(service.answers).toEqual({})
  await app.open("#/questions")
  await expect(row(page, COLOUR)).toContainText("You asked for more information on 2030-01-02 10:00 UTC")
  service.requests[COLOUR]!.item_changed = true
  await page.reload()
  await expect(row(page, COLOUR)).toContainText("The text was changed since")
})

test("a request that waits says that it is saved and that nobody is told of it", async ({ app, page }) => {
  await open(app, page)
  await page.getByLabel("I need more information:").fill("Which of the two signs?")
  await button(page, "Ask").click()
  await expect(page.getByTestId("asked-way")).toHaveText("The request is saved and waits until a session of the project reads it; nobody is told by itself.")
  await noSidewaysOverflow(page)
  service.requests[COLOUR]!.delivery = "confirmed"
  await page.reload()
  await expect(page.getByTestId("asked-way")).toHaveText("Taken by desk")
})

test("a request for information can be taken back, and the agent may have read it", async ({ app, page }) => {
  await open(app, page)
  const ask = async (words: string) => {
    await page.getByLabel("I need more information:").fill(words)
    await button(page, "Ask").click()
    await expect(page.getByTestId("asked")).toContainText(words)
  }
  await ask("Which of the two signs?")
  await page.getByLabel("I need more information:").fill("half a thought")
  await button(page, "Take the question back").click()
  await expect(page.getByTestId("asked")).toHaveText("You took your question back. The agent may have read it already.")
  await expect(button(page, "Take the question back")).toHaveCount(0)
  await expect(page.getByLabel("I need more information:")).toHaveValue("half a thought")
  expect(service.posts.at(-1)!.body.text).toBe("")
  await app.open("#/questions")
  await expect(row(page, COLOUR)).not.toContainText("You asked for more information")
  await noSidewaysOverflow(page)
  await touchTargets(page)
})

test("a request still pending can be taken back when its question has closed", async ({ app, page }) => {
  await open(app, page)
  await page.getByLabel("I need more information:").fill("Which of the two signs?")
  await button(page, "Ask").click()
  await expect(page.getByTestId("asked")).toContainText("Which of the two signs?")
  file.find((i) => i.key === COLOUR)!.state = "done"
  app.files["plan.json"] = plan(file, extra)
  service.items = structuredClone(file)
  await page.reload()
  await expect(page.getByText("This question is closed.")).toBeVisible()
  await expect(page.getByTestId("asked")).toContainText("Which of the two signs?")
  // Nothing new is asked about a closed question.
  await expect(page.getByLabel("I need more information:")).toHaveCount(0)
  await expect(page.getByLabel("Later, remind me on")).toHaveCount(0)
  await noSidewaysOverflow(page)
  await touchTargets(page)
  await button(page, "Take the question back").click()
  await expect(page.getByTestId("asked")).toHaveText("You took your question back. The agent may have read it already.")
  await expect(page.getByTestId("not-yet-status")).toHaveText("Saved")
  expect(service.posts.at(-1)!.body.text).toBe("")
})

test("a saved answer ends the reminder of its question", async ({ app, page }) => {
  await open(app, page)
  await dayField(page).fill("2099-05-04")
  await button(page, "Set reminder").click()
  await expect(page.getByTestId("reminder")).toBeVisible()
  await page.getByRole("radio", { name: /^Green/ }).click()
  await button(page, "Save answer").click()
  await expect(page.getByTestId("your-answer")).toBeVisible()
  await expect(page.getByTestId("reminder")).toHaveCount(0)
  // Read again, and no second write was needed for it.
  await page.reload()
  await expect(page.getByTestId("your-answer")).toBeVisible()
  await expect(page.getByTestId("reminder")).toHaveCount(0)
  expect(service.posts.map((p) => p.path)).toEqual(["later", "answer"])
})

test("a request this page cannot read is named, and the older one is not shown as in effect", async ({ app, page }) => {
  service.answerElsewhere("orchard:Q-OLD", ["x"])
  service.requests[COLOUR] = { options: [], labels: [], text: "the old words", login: "alex", at: "2030-01-02T10:00:00Z", seq: 41, to: "desk", delivery: "confirmed", item_changed: false }
  await open(app, page)
  await expect(page.getByTestId("asked")).toContainText("the old words")
  service.requests[COLOUR] = { seq: 42, unreadable: true }
  await page.evaluate(() => dispatchEvent(new Event("focus")))
  await expect(page.getByTestId("asked")).toHaveText("You asked for more information; this page cannot read it.")
  await expect(page.getByTestId("asked-way")).toHaveCount(0)
  await page.getByLabel("I need more information:").fill("Once more: which sign?")
  await button(page, "Ask").click()
  await expect(page.getByTestId("asked")).toContainText("Once more")
  expect(service.posts.at(-1)!.body.replaces).toBe(42)
})

test("what the login proxy does not pass yet is said so, keeps the words, and answers are saved", async ({ app, page }) => {
  service.unpassed = ["later", "more", "history"]
  await open(app, page)
  const status = page.getByTestId("not-yet-status")
  await dayField(page).fill("2099-05-04")
  await button(page, "Set reminder").click()
  await expect(status).toHaveText("Not saved: not switched on yet")
  await expect(dayField(page)).toHaveValue("2099-05-04")
  const words = page.getByLabel("I need more information:")
  await words.fill("Which of the two signs?")
  await button(page, "Ask").click()
  await expect(status).toHaveText("Not saved: not switched on yet")
  await expect(words).toHaveValue("Which of the two signs?")
  await expect(button(page, "Try again")).toHaveCount(0)
  await noSidewaysOverflow(page)
  await page.getByRole("radio", { name: /^Green/ }).click()
  await button(page, "Save answer").click()
  await expect(page.getByTestId("your-answer")).toBeVisible()
})

test("a reminder and a request with no known outcome stay for their item and are sent again unchanged", async ({ app, page }) => {
  service.silent = true
  await open(app, page)
  const status = page.getByTestId("not-yet-status")
  const words = page.getByLabel("I need more information:")
  await dayField(page).fill("2099-05-04")
  await button(page, "Set reminder").click()
  await expect(button(page, "Try again")).toBeEnabled({ timeout: 15_000 })
  // Away to another page and back.
  await toList(app, page)
  await open(app, page)
  await expect(status).toHaveText("Not confirmed yet")
  await expect(dayField(page)).toHaveValue("2099-05-04")
  await expect(dayField(page)).toBeDisabled()
  await expect(button(page, "Set reminder")).toBeDisabled()
  service.silent = false
  await button(page, "Try again").click()
  await expect(status).toHaveText("Saved")
  await expect(button(page, "Try again")).toHaveCount(0)

  service.silent = true
  await words.fill("Which of the two signs?")
  await button(page, "Ask").click()
  await expect(button(page, "Try again")).toBeEnabled({ timeout: 15_000 })
  // The state cannot be read for a while, so the form goes and comes.
  service.unread = 503
  await page.evaluate(() => dispatchEvent(new Event("focus")))
  await expect(words).toHaveCount(0)
  service.unread = null
  await page.evaluate(() => dispatchEvent(new Event("focus")))
  await expect(words).toHaveValue("Which of the two signs?")
  await expect(button(page, "Ask")).toBeDisabled()
  service.silent = false
  await button(page, "Try again").click()
  await expect(status).toHaveText("Saved")
  for (const path of ["later", "more"]) expect(new Set(service.posts.filter((p) => p.path === path).map((p) => p.text)).size).toBe(1)
})

test("a late reply ends only its own request, and a newer one keeps its words and its id", async ({ app, page }) => {
  let release!: () => void
  const late = new Promise<void>((done) => (release = done))
  // The first send alone gets its reply late.
  await page.route("**/next/api/later", (route) => late.then(() => route.fallback()), { times: 1 })
  await open(app, page)
  await dayField(page).fill("2099-05-04")
  await button(page, "Set reminder").click()
  await toList(app, page)
  await open(app, page)
  await button(page, "Try again").click()
  await expect(page.getByTestId("not-yet-status")).toHaveText("Saved")
  service.silent = true
  const words = page.getByLabel("I need more information:")
  await words.fill("Which of the two signs?")
  await button(page, "Ask").click()
  await expect(button(page, "Try again")).toBeEnabled({ timeout: 15_000 })
  service.silent = false
  const reads = service.reads
  release()
  // A saved reply has the state read anew.
  await expect.poll(() => service.reads).toBeGreaterThan(reads)
  await toList(app, page)
  await open(app, page)
  await expect(words).toHaveValue("Which of the two signs?")
  await expect(button(page, "Try again")).toBeEnabled()
})

// East and west of Greenwich, so that a day counted in UTC shows on one side or the other.
for (const { zone, before } of [
  { zone: "Pacific/Auckland", before: "2030-01-05T10:59:30Z" },
  { zone: "America/Los_Angeles", before: "2030-01-06T07:59:30Z" },
]) {
  test.describe(zone, () => {
    test.use({ timezoneId: zone })

    test("the question is back within a minute of the local midnight, also in an open tab", async ({ app, page }) => {
      await page.clock.install({ time: new Date(before) })
      service.later[COLOUR] = { day: "2030-01-06", seq: 7 }
      await app.open("#/questions")
      await expect(button(page, "Later (1)")).toBeVisible()
      const waiting = (await count(page).textContent())!
      await page.clock.runFor("01:00")
      await expect(row(page, COLOUR)).toBeVisible()
      await expect(button(page, "Later (1)")).toHaveCount(0)
      await expect(count(page)).not.toHaveText(waiting)
    })

    test("the page of the question drops the reminder within a minute of its day", async ({ app, page }) => {
      await page.clock.install({ time: new Date(before) })
      service.later[COLOUR] = { day: "2030-01-06", seq: 7 }
      await open(app, page)
      await expect(page.getByTestId("reminder")).toHaveText("Reminder set for 2030-01-06.")
      await page.clock.runFor("01:00")
      await expect(page.getByTestId("reminder")).toHaveCount(0)
    })
  })
}
