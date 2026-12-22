import type { Page } from "@playwright/test"
import { plan } from "./support/fixtures.ts"
import { Stub } from "./support/owner.ts"
import { extra, items } from "./support/questions.ts"
import { expect, noSidewaysOverflow, test, touchTargets } from "./support/test.ts"

const COLOUR = "harbour:Q-COLOUR"
const SAVED = "Saved under your login, alex, 2030-01-02 10:00 UTC"

let service: Stub

test.beforeEach(async ({ app, page }) => {
  const file = items()
  app.files = { "plan.json": plan(file, extra), "groups.json": { schema: 1, groups: [] } }
  service = new Stub()
  service.items = structuredClone(file)
  await service.attach(page)
  await app.open(`#/questions/${COLOUR}`)
  await expect(page.getByTestId("question-view")).toBeVisible()
})
test.afterEach(() => {
  expect(service.wrong).toEqual([])
})

const status = (page: Page) => page.getByTestId("answer-status")
const button = (page: Page, name: string) => page.getByRole("button", { name, exact: true })
const radio = (page: Page, name: string) => page.getByRole("radio", { name: new RegExp(`^${name}`) })
const title = (page: Page) => page.getByRole("heading", { level: 1 })
const words = (page: Page) => page.getByLabel("In your own words")
const focus = async (page: Page) => {
  const read = page.waitForResponse(/next\/api\/state/)
  await page.evaluate(() => dispatchEvent(new Event("focus")))
  await read
}
const hold = () => {
  let release!: () => void
  service.gate = new Promise((done) => (release = done))
  return release
}

test("after an unknown outcome a reply without the form of the service leaves it Not confirmed yet", async ({ page }) => {
  service.fail = ["unsent", "unsent", "unsent", "unsent", "gone", "gone", "gone", "gone"]
  await radio(page, "Blue").click()
  await button(page, "Save answer").click()
  await expect(button(page, "Try again")).toBeEnabled({ timeout: 15_000 })
  // The reload sends it again, and what answers then does not say whether anything was saved.
  await page.reload()
  await expect.poll(() => service.posts.length, { timeout: 15_000 }).toBe(8)
  await expect(button(page, "Try again")).toBeEnabled()
  await expect(status(page)).toHaveText("Not confirmed yet")
  await button(page, "Try again").click()
  await expect(status(page)).toHaveText(SAVED)
  expect(new Set(service.posts.map((p) => p.text)).size).toBe(1)
})

test("the newer answer of a 409 is shown without another read", async ({ page }) => {
  await radio(page, "Blue").click()
  service.answerElsewhere(COLOUR, ["green"], "from the phone")
  service.unread = 500
  const reads = service.reads
  await button(page, "Save answer").click()
  await expect(status(page)).toContainText("A newer answer is saved.")
  await expect(status(page)).toContainText("Green; from the phone")
  expect(service.reads).toBe(reads)
})

test("a late confirmation does not replace a newer answer", async ({ page }) => {
  service.fail = ["lost"]
  await radio(page, "Blue").click()
  await button(page, "Save answer").click()
  await expect.poll(() => service.posts.length).toBe(1)
  const release = hold()
  service.answerElsewhere(COLOUR, ["green"], "from the phone")
  await focus(page)
  await expect.poll(() => service.posts.length).toBe(2)
  service.unread = 500
  release()
  await expect(page.getByTestId("your-answer")).toHaveText("Your answer: Green; from the phone")
})

test("two tabs keep their own drafts for one question, and the later save meets the 409 of the earlier one", async ({ app, page, context }) => {
  const second = await context.newPage()
  await second.route("**/*.json", (route) => {
    const content = app.files[new URL(route.request().url()).pathname.split("/").at(-1)!]
    return content === undefined ? route.fulfill({ status: 404 }) : route.fulfill({ contentType: "application/json", body: JSON.stringify(content) })
  })
  await service.attach(second)
  await second.goto(`${app.base}#/questions/${COLOUR}`)

  await radio(page, "Blue").click()
  await words(page).fill("from the first tab")
  await expect(words(second)).toHaveValue("")
  await radio(second, "Green").click()
  await words(second).fill("from the second tab")
  await page.reload()
  await expect(words(page)).toHaveValue("from the first tab")
  await expect(radio(page, "Blue")).toBeChecked()
  await button(page, "Save answer").click()
  await expect(status(page)).toHaveText(SAVED)

  await expect(words(second)).toHaveValue("from the second tab")
  await button(second, "Save answer").click()
  await expect(status(second)).toContainText("A newer answer is saved.")
  await expect(status(second)).toContainText("Blue; from the first tab")
  await expect(words(second)).toHaveValue("from the second tab")
  expect(service.posts[1]!.body).toMatchObject({ options: ["green"], replaces: 0 })
})

test("a reload keeps the draft, the pending answer, the pending undo and the notice, all of them in the tab", async ({ page }) => {
  service.saveElsewhere(["harbour", "orchard"])
  service.saveElsewhere(["orchard", "harbour"])
  await focus(page)
  service.items.find((i) => i.key === COLOUR)!.title = "Which colour should the new signs have?"
  await words(page).fill("a dark one")
  await button(page, "Save answer").click()
  await expect(status(page)).toContainText("The question has changed.")

  service.fail = ["unsent", "unsent", "unsent", "unsent"]
  await page.getByRole("link", { name: "All questions" }).click()
  await page.getByRole("link", { name: /On which days/ }).click()
  await page.getByRole("checkbox", { name: /^Monday/ }).click()
  await button(page, "Save answer").click()
  await expect(button(page, "Try again")).toBeEnabled({ timeout: 15_000 })
  const answer = service.posts.at(-1)!.text

  service.fail = ["unsent", "unsent", "unsent", "unsent"]
  await page.getByRole("link", { name: /^Projects/ }).filter({ visible: true }).click()
  await button(page, "Undo").click()
  await expect(button(page, "Undo")).toBeEnabled({ timeout: 15_000 })
  const undo = service.posts.at(-1)!.text

  await page.getByRole("link", { name: /^Questions/ }).filter({ visible: true }).click()
  await page.getByRole("button", { name: /^Not ready to answer/ }).click()
  await page.getByRole("link", { name: /old ladder/ }).click()
  await words(page).fill("not sent")
  expect(await page.evaluate(() => Object.keys(localStorage))).toEqual([])

  const sent = service.posts.length
  await page.reload()
  await expect(words(page)).toHaveValue("not sent")
  await expect.poll(() => service.posts.length).toBe(sent + 1)
  expect(service.posts.at(-1)!.text).toBe(answer)
  await page.goto(page.url().replace("orchard:Q-OLD", COLOUR))
  await expect(status(page)).toContainText("The question has changed.")
  await expect(title(page)).toHaveText("Which colour should the new signs have?")
  await page.getByRole("link", { name: /^Projects/ }).filter({ visible: true }).click()
  await button(page, "Undo").click()
  await expect.poll(() => service.posts.length).toBe(sent + 2)
  expect(service.posts.at(-1)!.text).toBe(undo)
})

test("the one choice can be taken back, so that words alone are saved", async ({ page }) => {
  await expect(button(page, "Clear choice")).toHaveCount(0)
  await radio(page, "Green").click()
  await words(page).fill("neither, ask the harbour master")
  await noSidewaysOverflow(page)
  await touchTargets(page)
  await button(page, "Clear choice").click()
  await expect(radio(page, "Green")).not.toBeChecked()
  await expect(button(page, "Clear choice")).toHaveCount(0)
  await button(page, "Save answer").click()
  await expect(status(page)).toHaveText(SAVED)
  expect(service.posts[0]!.body).toMatchObject({ options: [], text: "neither, ask the harbour master" })
})
