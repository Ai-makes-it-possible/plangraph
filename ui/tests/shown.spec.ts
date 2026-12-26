import type { Page } from "@playwright/test"
import { plan, type FixtureItem } from "./support/fixtures.ts"
import { digestOf, Stub } from "./support/owner.ts"
import { extra, items } from "./support/questions.ts"
import { expect, noSidewaysOverflow, test, touchTargets } from "./support/test.ts"

const UNKNOWN = "It is not known which questions are answered."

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

const count = (page: Page) => page.getByTestId("question-count").filter({ visible: true })
const row = (page: Page, key: string) => page.locator(`[data-testid="question"][data-key="${key}"]`).getByRole("link")
const title = (page: Page) => page.getByRole("heading", { level: 1 })
const focus = (page: Page) => page.evaluate(() => dispatchEvent(new Event("focus")))

test("until the state has been read once, no number and no claim about what is answered", async ({ app, page }) => {
  service.unread = 500
  service.answerElsewhere("harbour:Q-COLOUR", ["blue"])
  await app.open("#/questions")
  await expect(page.getByText(UNKNOWN)).toBeVisible()
  await expect(count(page)).toHaveCount(0)
  await expect(page.getByTestId("waiting-count")).toHaveCount(0)
  await noSidewaysOverflow(page)
  await touchTargets(page)
  service.unread = null
  await focus(page)
  await expect(count(page)).toHaveText("2")
  await expect(page.getByText(UNKNOWN)).toHaveCount(0)
  // A later failed read keeps what was read.
  service.unread = 500
  await focus(page)
  await expect(count(page)).toHaveText("2")
})

test("the heading of a question gets the focus, and on the way back its row", async ({ app, page }) => {
  await app.open("#/questions")
  await row(page, "harbour:Q-DAYS").focus()
  await page.keyboard.press("Enter")
  await expect(title(page)).toBeFocused()
  await page.getByRole("link", { name: "All questions" }).click()
  await expect(row(page, "harbour:Q-DAYS")).toBeFocused()

  await page.getByRole("button", { name: /^Yours later/ }).click()
  await row(page, "orchard:Q-OLD").click()
  await expect(title(page)).toBeFocused()
  await page.goBack()
  await expect(row(page, "orchard:Q-OLD")).toBeFocused()
})

test("a value of choices.multiple other than true gives one choice, as in the service", async ({ app, page }) => {
  const days = file.find((i) => i.key === "harbour:Q-DAYS")!
  ;(days.choices as { multiple?: unknown }).multiple = "yes"
  service.items = structuredClone(file)
  app.files["plan.json"] = plan(file, extra)
  await app.open("#/questions/harbour:Q-DAYS")
  await expect(page.getByRole("radio")).toHaveCount(3)
  await expect(page.getByRole("checkbox")).toHaveCount(0)
})

test("the stub refuses two options where only one can be chosen", async ({ app, page }) => {
  await app.open("#/questions")
  const send = (key: string, options: string[]) => {
    const body = { request_id: crypto.randomUUID(), key, options, text: "", replaces: 0, shown: digestOf(file.find((i) => i.key === key)!) }
    return page.evaluate(async ({ text, login }) => {
      const response = await fetch("/next/api/answer", {
        method: "POST",
        headers: { "Content-Type": "application/json", "Plangraph-Login": login },
        body: text,
      })
      return [response.status, ((await response.json()) as { saved: boolean }).saved]
    }, { text: JSON.stringify(body), login: service.login })
  }
  expect(await send("harbour:Q-COLOUR", ["blue", "green"])).toEqual([422, false])
  expect(await send("harbour:Q-DAYS", ["mon", "fri"])).toEqual([200, true])
})

test("a waiting question of a hidden project has its row and counts in the menu", async ({ app, page }) => {
  app.files["groups.json"] = { schema: 1, groups: [], projects: [{ project: "harbour", hidden: true }] }
  await app.open("#/questions")
  await expect(row(page, "harbour:Q-COLOUR")).toBeVisible()
  await expect(row(page, "harbour:Q-DAYS")).toBeVisible()
  await expect(count(page)).toHaveText("3")
})

test("the stub distinguishes a missing login header from an empty one", async ({ app, page }) => {
  await app.open("#/questions")
  const key = "harbour:Q-COLOUR"
  const body = { request_id: crypto.randomUUID(), key, options: ["blue"], text: "", replaces: 0, shown: digestOf(file.find((i) => i.key === key)!) }
  const send = (login?: string) => page.evaluate(async ({ body, login }) => {
    const reply = await fetch("/next/api/answer", {
      method: "POST",
      headers: { "Content-Type": "application/json", ...(login !== undefined && { "Plangraph-Login": login }) },
      body: JSON.stringify(body),
    })
    return reply.status
  }, { body, login })
  expect(await send("")).toBe(403)
  expect(service.answers).toEqual({})
  expect(await send()).toBe(200)
  expect(service.answers[key]?.login).toBe(service.login)
})
