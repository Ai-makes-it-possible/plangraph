import type { Page } from "@playwright/test"
import { plan } from "./support/fixtures.ts"
import { Stub } from "./support/owner.ts"
import { extra, items } from "./support/questions.ts"
import { expect, noSidewaysOverflow, test, touchTargets } from "./support/test.ts"

const COLOUR = "harbour:Q-COLOUR"
const SAVED = "Saved under your login, alex, 2030-01-02 10:00 UTC"
const STORED = `plangraph-ui.answer:${COLOUR}`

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

test("a confirmed save removes only the draft it has sent", async ({ page }) => {
  const release = hold()
  await radio(page, "Blue").click()
  await button(page, "Save answer").click()
  await expect(status(page)).toHaveText("Saving…")
  // Another tab of the same browser types while the reply is under way.
  const green = { id: "green", label: "Green", consequence: "It matches the sheds." }
  const other = { options: [green], text: "typed in another tab", base: 0, request: null }
  await page.evaluate(([key, value]) => localStorage.setItem(key!, value!), [STORED, JSON.stringify(other)])
  release()
  await expect(words(page)).toHaveValue("typed in another tab")
  await expect(radio(page, "Green")).toBeChecked()
  expect(await page.evaluate((key) => localStorage.getItem(key), STORED)).toContain("typed in another tab")
})

test("a second tab repeats the pending request without writing over a newer draft", async ({ app, page, context }) => {
  service.fail = ["unsent", "unsent", "unsent", "unsent"]
  await radio(page, "Blue").click()
  await button(page, "Save answer").click()
  await expect(button(page, "Try again")).toBeEnabled({ timeout: 15_000 })

  // The second tab has read the pending request; it cannot send it before it has read the state.
  service.unread = 500
  const second = await context.newPage()
  await second.route("**/*.json", (route) => {
    const content = app.files[new URL(route.request().url()).pathname.split("/").at(-1)!]
    return content === undefined ? route.fulfill({ status: 404 }) : route.fulfill({ contentType: "application/json", body: JSON.stringify(content) })
  })
  await service.attach(second)
  await second.goto(`${app.base}#/questions/${COLOUR}`)
  await expect(button(second, "Copy answer")).toBeVisible()

  await words(page).fill("typed in the first tab")
  service.unread = null
  await focus(second)
  await expect(words(second)).toHaveValue("typed in the first tab")
  expect(service.posts).toHaveLength(5)
  expect(service.posts[4]!.text).toBe(service.posts[0]!.text)
  expect(await page.evaluate((key) => localStorage.getItem(key), STORED)).toContain("typed in the first tab")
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
