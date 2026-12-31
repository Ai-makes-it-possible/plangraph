import type { Page } from "@playwright/test"
import { plan, stamp } from "./support/fixtures.ts"
import { Stub } from "./support/owner.ts"
import { extra, items, MARKUP } from "./support/questions.ts"
import { expect, noSidewaysOverflow, openAgentRows, test, touchTargets } from "./support/test.ts"

const COLOUR = "harbour:Q-COLOUR"
const SAVED = "Saved under your login, alex, 2030-01-02 10:00 UTC"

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

const waiting = (page: Page) => page.getByRole("list", { name: "Waiting for your answer" }).getByTestId("question")
const answered = (page: Page) => page.getByRole("list", { name: "Answered" }).getByTestId("question")
const count = (page: Page) => page.getByTestId("question-count").filter({ visible: true })
const status = (page: Page) => page.getByTestId("answer-status")
const button = (page: Page, name: string) => page.getByRole("button", { name, exact: true })
const radio = (page: Page, name: string) => page.getByRole("radio", { name: new RegExp(`^${name}`) })
const box = (page: Page, name: string) => page.getByRole("checkbox", { name: new RegExp(`^${name}`) })
const words = (page: Page) => page.getByLabel("In your own words")
const bodies = () => service.posts.map((p) => p.body)
const view = async (app: { open: (hash: string) => Promise<void> }, page: Page, key = COLOUR) => {
  await app.open(`#/questions/${key}`)
  await expect(page.getByTestId("question-view")).toBeVisible()
}
const focus = (page: Page) => page.evaluate(() => dispatchEvent(new Event("focus")))

test("T3: the menu counts the questions that are asked; the others are folded as yours later", async ({ app, page }) => {
  await app.open()
  await page.getByRole("link", { name: /^Questions/ }).filter({ visible: true }).click()
  await expect(page).toHaveURL(/#\/questions$/)
  await expect(waiting(page)).toHaveCount(3)
  await expect(count(page)).toHaveText("3")
  await expect(waiting(page).nth(0)).toContainText("Which colour should the harbour signs have?")
  await expect(waiting(page).nth(0)).toContainText("Blocks 2 items")
  await expect(waiting(page).nth(0)).toContainText("10 days old")
  await expect(waiting(page).nth(0)).toContainText("Deadline 2020-01-01, over")
  await expect(waiting(page).nth(1)).toContainText("On which days")
  const fold = page.getByRole("button", { name: "Yours later (2)" })
  await expect(fold).toHaveAttribute("aria-expanded", "false")
  await expect(page.getByText("Fit the new gate key")).toHaveCount(0)
  await fold.click()
  const later = page.getByRole("list", { name: "Yours later" }).getByTestId("question")
  await expect(later.getByTestId("reason")).toHaveText(["Not asked yet", "Not asked yet"])
  // An old check is shown and takes nothing away.
  await expect(waiting(page).filter({ hasText: "Which ladder do we buy?" }).getByTestId("checked")).toHaveText("Checked 3 days ago: the store list")
  await noSidewaysOverflow(page)
  await touchTargets(page)
})

test("one question: the sentence, what it blocks, the options and no choice made in advance", async ({ app, page }) => {
  await view(app, page)
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Which colour should the harbour signs have?")
  await expect(page.getByTestId("path")).toHaveText("Questions›Q-COLOUR")
  const blocks = page.getByTestId("blocks")
  await expect(blocks).toContainText("Blocks 2 items")
  await expect(blocks.getByRole("link")).toHaveText([/Paint the signs/, /Install the signs/])
  await expect(blocks).toContainText("the new signs")
  await expect(page.getByTestId("question-view")).toContainText("Deadline 2020-01-01, over")
  await expect(radio(page, "Blue")).not.toBeChecked()
  await expect(radio(page, "Green")).not.toBeChecked()
  await expect(page.getByTestId("mark")).toHaveText(["taken without an answer"])
  await expect(page.getByTestId("question-view")).toContainText("It reads well at dusk.")
  await expect(status(page)).toHaveText("Not answered yet")
  await expect(button(page, "Save answer")).toBeDisabled()
  await expect(page.getByText("Decision parts:")).toHaveCount(0)
  await expect(page.getByTestId("question-text")).toHaveText("The old signs are faded.")
  await expect(page.getByTestId("question-text")).toBeVisible()
  await expect(page.getByText("Full description")).toHaveCount(0)
  await noSidewaysOverflow(page)
  await touchTargets(page)
})

test("answer by pointer: Saved after the reply, then Taken without a reload", async ({ app, page }) => {
  let release!: () => void
  service.gate = new Promise((done) => (release = done))
  await view(app, page)
  await radio(page, "Green").click()
  await words(page).fill("but a dark green")
  await button(page, "Save answer").click()
  await expect(status(page)).toHaveText("Saving…")
  await expect(words(page)).toBeDisabled()
  await expect(page.getByText("Saved under")).toHaveCount(0)
  release()
  await expect(status(page)).toHaveText(SAVED)
  expect(bodies()).toEqual([{ request_id: expect.any(String), key: COLOUR, options: ["green"], text: "but a dark green", replaces: 0, shown: expect.any(String) }])
  await expect(page.getByTestId("delivery")).toHaveText("Not read by desk yet")
  await expect(page.getByTestId("your-answer")).toContainText("Green")
  await expect(page.getByText(/approved|signed/i)).toHaveCount(0)
  expect(await page.evaluate(() => Object.keys(sessionStorage).filter((k) => k.includes("answer")))).toEqual([])
  service.answers[COLOUR]!.delivery = "confirmed"
  await focus(page)
  await expect(page.getByTestId("delivery")).toHaveText("Taken by desk")
  await expect(count(page)).toHaveText("2")
  await page.getByRole("link", { name: "All questions" }).click()
  await expect(waiting(page)).toHaveCount(2)
  await expect(answered(page)).toHaveCount(1)
  await expect(answered(page)).toContainText("Which colour")
})

test("answer by keyboard alone; a digit chooses, but not while he types", async ({ app, page }) => {
  await app.open("#/questions")
  await waiting(page).first().getByRole("link").focus()
  await page.keyboard.press("Enter")
  await expect(page.getByTestId("question-view")).toBeVisible()
  await expect(radio(page, "Green")).toBeEnabled()
  await page.keyboard.press("2")
  await expect(radio(page, "Green")).toBeChecked()
  await page.keyboard.press("1")
  await expect(radio(page, "Blue")).toBeChecked()
  await page.keyboard.press("9")
  await expect(radio(page, "Blue")).toBeChecked()
  await words(page).focus()
  await page.keyboard.type("2")
  await expect(radio(page, "Blue")).toBeChecked()
  await button(page, "Save answer").focus()
  await page.keyboard.press("Enter")
  await expect(status(page)).toHaveText(SAVED)
  expect(bodies()[0]).toMatchObject({ options: ["blue"], text: "2" })
})

test("several options, and free text alone", async ({ app, page }) => {
  await view(app, page, "harbour:Q-DAYS")
  await expect(page.getByTestId("otherwise")).toHaveText("Without your answer: the tides decide.")
  await expect(page.getByTestId("question-view")).toContainText("the tide table")
  await box(page, "Monday").click()
  await page.keyboard.press("3")
  await expect(box(page, "Friday")).toBeChecked()
  await button(page, "Save answer").click()
  await expect(status(page)).toHaveText(SAVED)
  expect(bodies()[0]).toMatchObject({ options: ["mon", "fri"], text: "" })
  await box(page, "Monday").click()
  await box(page, "Friday").click()
  await expect(button(page, "Save answer")).toBeDisabled()
  await words(page).fill("only at high tide")
  await button(page, "Save answer").click()
  await expect.poll(() => service.posts.length).toBe(2)
  expect(bodies()[1]).toMatchObject({ options: [], text: "only at high tide", replaces: service.answers["harbour:Q-DAYS"]!.seq - 1 })
})

test("Not saved keeps options, text and request, also after a reload", async ({ app, page }) => {
  service.fail = ["refuse", "refuse"]
  await view(app, page)
  await radio(page, "Green").click()
  await words(page).fill("dark")
  await button(page, "Save answer").click()
  await expect(status(page)).toHaveText("Not saved: the keeper refused")
  await noSidewaysOverflow(page)
  await touchTargets(page)
  await page.reload()
  await expect.poll(() => service.posts.length).toBe(2)
  await expect(status(page)).toHaveText("Not saved: the keeper refused")
  await expect(radio(page, "Green")).toBeChecked()
  await expect(words(page)).toHaveValue("dark")
  await button(page, "Try again").click()
  await expect(status(page)).toHaveText(SAVED)
  expect(new Set(service.posts.map((p) => p.text)).size).toBe(1)
  expect(service.posts).toHaveLength(3)
})

test("a changed answer gets a new request_id", async ({ app, page }) => {
  service.fail = ["refuse"]
  await view(app, page)
  await radio(page, "Green").click()
  await button(page, "Save answer").click()
  await expect(status(page)).toContainText("Not saved")
  await words(page).fill("a new thought")
  await button(page, "Save answer").click()
  await expect(status(page)).toHaveText(SAVED)
  expect(bodies()[1]!.request_id).not.toBe(bodies()[0]!.request_id)
})

test("what he typed and did not send is still there later", async ({ app, page }) => {
  await view(app, page)
  await radio(page, "Green").click()
  await words(page).fill("not sent yet")
  await page.reload()
  await expect(words(page)).toHaveValue("not sent yet")
  await expect(radio(page, "Green")).toBeChecked()
  expect(service.posts).toEqual([])
})

test("an answer that storage does not take still lasts while the page does, and is saved", async ({ app, page }) => {
  await page.addInitScript(() => {
    Storage.prototype.setItem = () => {
      throw new Error("full")
    }
  })
  await view(app, page)
  await words(page).fill("kept in memory")
  await page.getByRole("link", { name: "All questions" }).click()
  await waiting(page).first().getByRole("link").click()
  await expect(words(page)).toHaveValue("kept in memory")
  await button(page, "Save answer").click()
  await expect(status(page)).toHaveText(SAVED)
})

test("an unknown outcome is repeated, stays Not confirmed yet and is repeated unchanged after a reload", async ({ app, page }) => {
  service.fail = ["unsent", "unsent", "unsent", "unsent"]
  await view(app, page)
  await radio(page, "Blue").click()
  await button(page, "Save answer").click()
  await expect(status(page)).toHaveText("Not confirmed yet")
  await expect(button(page, "Try again")).toBeEnabled({ timeout: 15_000 })
  expect(service.posts).toHaveLength(4)
  await expect(page.getByText("Saved under")).toHaveCount(0)
  await page.reload()
  await expect(status(page)).toHaveText(SAVED)
  expect(service.posts).toHaveLength(5)
  expect(new Set(service.posts.map((p) => p.text)).size).toBe(1)
})

test("a newer answer is shown, and replaced only on a yes", async ({ app, page }) => {
  await view(app, page)
  await radio(page, "Blue").click()
  const newer = service.answerElsewhere(COLOUR, ["green"], "from the phone").seq
  await button(page, "Save answer").click()
  await expect(status(page)).toContainText("A newer answer is saved.")
  await expect(status(page)).toContainText(SAVED)
  await expect(status(page)).toContainText("Green; from the phone")
  await expect(radio(page, "Blue")).toBeChecked()
  await noSidewaysOverflow(page)
  await touchTargets(page)
  expect(service.posts).toHaveLength(1)
  await button(page, "Replace it").click()
  await expect(status(page)).toHaveText(SAVED)
  expect(bodies()[1]).toEqual({ ...bodies()[0], request_id: expect.any(String), replaces: newer })
  expect(bodies()[1]!.request_id).not.toBe(bodies()[0]!.request_id)
})

test("on a conflict he can keep the newer answer", async ({ app, page }) => {
  await view(app, page)
  await radio(page, "Blue").click()
  service.answerElsewhere(COLOUR, ["green"])
  await button(page, "Save answer").click()
  await button(page, "Keep that answer").click()
  await expect(radio(page, "Green")).toBeChecked()
  await expect(status(page)).toHaveText(SAVED)
  expect(service.posts).toHaveLength(1)
})

test("a question that changed after the answer can be answered again", async ({ app, page }) => {
  const old = service.answerElsewhere(COLOUR, ["blue"], "", { item_changed: true }).seq
  await view(app, page)
  await expect(page.getByTestId("changed")).toHaveText("The question was changed after your answer. You can answer it again below.")
  await expect(radio(page, "Blue")).not.toBeChecked()
  await radio(page, "Green").click()
  await button(page, "Save answer").click()
  await expect.poll(() => bodies()[0]?.replaces).toBe(old)
  await expect(page.getByTestId("changed")).toHaveCount(0)
})

test("a closed item and an item that does not wait have no form", async ({ app, page }) => {
  for (const [key, line] of [["orchard:Q-DONE", "This question is closed."], ["harbour:PAINT", "This item does not wait for you."]]) {
    await view(app, page, key)
    await expect(page.getByText(line!)).toBeVisible()
    await expect(page.getByRole("radio")).toHaveCount(0)
    await expect(page.getByRole("textbox")).toHaveCount(0)
    await expect(button(page, "Save answer")).toHaveCount(0)
  }
})

test("references: the known forms become links or text of the plan; the rest stays text", async ({ app, page }) => {
  await view(app, page)
  const refs = page.getByTestId("references")
  await expect(refs.getByRole("link")).toHaveCount(3)
  await expect(refs.getByRole("link", { name: /pr:#3/ })).toHaveAttribute("href", "https://github.com/example-org/harbour/pull/3")
  await expect(refs.getByRole("link", { name: /doc:docs\/signs\.md/ })).toHaveAttribute(
    "href",
    "https://github.com/example-org/harbour/blob/HEAD/docs/signs.md",
  )
  await expect(refs).toContainText("The harbour uses two colours at most.")
  await expect(refs).toContainText("D-99: text not in this file")
  await expect(refs).toContainText("pr:elsewhere#4")
  await expect(refs).toContainText("https://elsewhere.invalid/x")
  await radio(page, "Green").click()
  await refs.getByRole("link", { name: /Paint the signs/ }).click()
  await expect(page.getByTestId("details")).toContainText("harbour:PAINT")
  await page.goBack()
  await expect(radio(page, "Green")).toBeChecked()
})

test("the text of an item is text, never markup", async ({ app, page }) => {
  await view(app, page, "orchard:Q-OLD")
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("<b>Shall we keep the old ladder?</b>")
  await page.getByText("Full description").click()
  await expect(page.getByText(MARKUP)).toBeVisible()
  await expect(page.locator("main img, main b")).toHaveCount(0)
  expect(await page.evaluate(() => (window as unknown as { hit?: number }).hit)).toBeUndefined()
})

/** Nothing can be typed or chosen, and one sentence says why. */
const closed = async (page: Page, why: string) => {
  await expect(page.getByTestId("answer-reason")).toHaveText(why)
  await expect(words(page)).toBeDisabled()
  await expect(radio(page, "Green")).toBeDisabled()
  await expect(button(page, "Save answer")).toHaveCount(0)
  await expect(button(page, "Copy answer")).toHaveCount(0)
  await page.keyboard.press("2")
  await expect(radio(page, "Green")).not.toBeChecked()
  expect(await page.evaluate(() => Object.keys(sessionStorage))).toEqual([])
  expect(service.posts).toEqual([])
}

test("for a login that may not write the form is closed and says why", async ({ app, page }) => {
  service.canWrite = false
  service.login = "visitor"
  await view(app, page)
  await closed(page, "Only the owner can save answers")
  await noSidewaysOverflow(page)
  await touchTargets(page)
})

test("where the path does not answer the form is closed and says so", async ({ app, page }) => {
  service.down = 404
  await view(app, page)
  await closed(page, "Saving is not reachable now")
  await expect(count(page)).toHaveCount(0)
})

test("the form is closed until the service has said who is logged in", async ({ app, page }) => {
  let release!: () => void
  const gate = new Promise<void>((done) => (release = done))
  await page.route("**/next/api/state", async (route) => {
    await gate
    await route.fallback()
  })
  await view(app, page)
  await closed(page, "Waiting for the service to say who is logged in.")
  release()
  await expect(words(page)).toBeEnabled()
  await expect(page.getByTestId("answer-reason")).toHaveCount(0)
})

test("a draft that was stored without a viewer is dropped", async ({ app, page }) => {
  await page.addInitScript((key) => {
    const draft = JSON.stringify({ options: [], text: "typed by nobody known", base: 0 })
    sessionStorage.setItem(`plangraph-ui.answer:${key}`, draft)
    sessionStorage.setItem(`plangraph-ui.answer:${JSON.stringify([null, key])}`, draft)
  }, COLOUR)
  await view(app, page)
  await expect(words(page)).toBeEnabled()
  await expect(words(page)).toHaveValue("")
  expect(await page.evaluate(() => Object.keys(sessionStorage))).toEqual([])
})

test("when the service stops answering the answer can be copied", async ({ app, page, context }) => {
  await context.grantPermissions(["clipboard-read", "clipboard-write"])
  await view(app, page)
  await radio(page, "Green").click()
  await words(page).fill("dark")
  service.unread = 500
  await focus(page)
  await expect(page.getByTestId("answer-reason")).toHaveText("Saving is not reachable now")
  await expect(button(page, "Save answer")).toHaveCount(0)
  await button(page, "Copy answer").click()
  await expect(page.getByText("Copied")).toBeVisible()
  expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(`${COLOUR}\nOptions: green\ndark`)
  expect(service.posts).toEqual([])
})

test("without a clipboard the text to copy stands there", async ({ app, page }) => {
  await page.addInitScript(() => Object.defineProperty(navigator, "clipboard", { value: undefined }))
  await view(app, page)
  await radio(page, "Green").click()
  service.unread = 500
  await focus(page)
  await button(page, "Copy answer").click()
  await expect(page.getByLabel("Copy this text")).toHaveValue(`${COLOUR}\nOptions: green\n`)
  await noSidewaysOverflow(page)
  await touchTargets(page)
})

test("the mark for waiting items links to the question", async ({ app, page }) => {
  app.files["agents.json"] = {
    generated_at: stamp(60),
    hosts: [{ host: "host-one", readable: true, collected_at: stamp(60), agents: [{ host: "host-one", name: "w1", item: "harbour:Q-DAYS", state: "working" }] }],
  }
  await app.open("#/now")
  await expect(page.getByRole("img", { name: "An agent waits for the owner" })).toBeVisible()
  await openAgentRows(page)
  await page.getByRole("link", { name: "waits for the owner" }).click()
  await expect(page).toHaveURL(/#\/questions\/harbour:Q-DAYS$/)
  await app.open("#/project/harbour?open=other&phase=PLAN&item=Q-DAYS")
  await page.getByTestId("details").getByRole("link", { name: "waits for the owner" }).click()
  await expect(page).toHaveURL(/#\/questions\/harbour:Q-DAYS$/)
})

test("an address of no item says so", async ({ app, page }) => {
  await app.open("#/questions/harbour:GONE")
  await expect(page.getByText("There is no item harbour:GONE in the plan.")).toBeVisible()
})

test("a question is one row in the list; its text and its answers are only on its own page, the text above them", async ({ app, page }) => {
  service.answerElsewhere("harbour:Q-DAYS", ["mon"])
  await app.open("#/questions")
  await page.getByRole("button", { name: /^Yours later/ }).click()
  const rows = page.getByTestId("question")
  await expect(rows).toHaveCount(5)
  const keys = await rows.evaluateAll((all) => all.map((row) => row.getAttribute("data-key")))
  expect(new Set(keys).size).toBe(keys.length)
  await expect(page.getByText("The old signs are faded.")).toHaveCount(0)
  await expect(page.locator("main").getByRole("radio")).toHaveCount(0)
  await expect(page.locator("main").getByRole("checkbox")).toHaveCount(0)
  await expect(page.locator("main").getByRole("textbox")).toHaveCount(0)

  await waiting(page).filter({ hasText: "Which colour" }).getByRole("link").click()
  const text = page.getByTestId("question-text")
  await expect(text).toContainText("The old signs are faded.")
  expect((await text.boundingBox())!.y).toBeLessThan((await page.getByRole("radio").first().boundingBox())!.y)
})

test("the list follows the saved order of the projects, also right after a change of it", async ({ app, page }) => {
  const titles = waiting(page).locator("a > span:first-child")
  const [colour, days, ladder] = ["Which colour should the harbour signs have?", "On which days may the crane run?", "Which ladder do we buy?"]
  const to = (name: RegExp) => page.getByRole("link", { name }).filter({ visible: true }).click()
  await app.open("#/questions")
  await expect(titles).toHaveText([colour, days, ladder])

  await to(/^Projects/)
  await page.getByRole("button", { name: "Change order", exact: true }).click()
  await page.getByRole("button", { name: "Move orchard up", exact: true }).click()
  await page.getByRole("button", { name: "Save", exact: true }).click()
  await expect(page.getByRole("button", { name: "Change order", exact: true })).toBeVisible()
  await to(/^Questions/)
  await expect(titles).toHaveText([ladder, colour, days])

  // An order saved elsewhere reaches the open list with the next read.
  service.saveElsewhere(["harbour", "orchard"])
  await page.evaluate(() => dispatchEvent(new Event("focus")))
  await expect(titles).toHaveText([colour, days, ladder])
})
