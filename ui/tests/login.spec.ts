/** What the page holds of one login is not shown to another, sent for it or stored for it. */
import type { Page } from "@playwright/test"
import { item, plan } from "./support/fixtures.ts"
import { Stub } from "./support/owner.ts"
import { extra, items } from "./support/questions.ts"
import { expect, test, type App } from "./support/test.ts"

const COLOUR = "harbour:Q-COLOUR"
const DAYS = "harbour:Q-DAYS"
const SAVED = "Saved under your login, alex, 2030-01-02 10:00 UTC"
const PRIVATE = "Only for my own eyes"
const DRAFT = "A draft of my own"
const MORE = "One more word of mine"
/** Orders of the projects; none is the alphabetical one. */
const PLANNED = ["quarry", "harbour", "orchard"]
const FORMER = ["harbour", "quarry", "orchard"]
const ORDERED = ["orchard", "quarry", "harbour"]
const DRAFTED = ["quarry", "orchard", "harbour"]

let service: Stub

test.beforeEach(async ({ app, page }) => {
  const file = items()
  app.files = {
    "plan.json": plan([...file, item("quarry", "Q-STONE", "open", "STONE")], extra),
    "groups.json": { schema: 1, groups: [], projects: PLANNED.map((project, i) => ({ project, order: i + 1 })) },
  }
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
const names = (page: Page) =>
  page.getByRole("table", { name: "Projects", exact: true }).getByTestId("project-row").evaluateAll((rows) => rows.map((r) => r.getAttribute("data-project")))
/** To another page of the same document, so that what is under way goes on. */
const go = (page: Page, hash: string) => page.evaluate((next) => void (location.hash = next), hash)
const focus = async (page: Page) => {
  const read = page.waitForResponse(/next\/api\/state/)
  await page.evaluate(() => dispatchEvent(new Event("focus")))
  await read
}
/** What the tab keeps of the answers and the undo of one login. */
const kept = (page: Page, login: string) =>
  page.evaluate((name) => Object.entries(sessionStorage).filter(([key, value]) => key.includes(`"${name}"`) || value.includes(`"by":"${name}"`)).sort(), login)

/** No page shows what the owner saved, typed or began, nor offers to go on with it. */
async function nothingOfAlex(page: Page) {
  await go(page, `#/questions/${COLOUR}`)
  await expect(words(page)).toHaveValue("")
  await expect(page.getByTestId("your-answer")).toHaveCount(0)
  await expect(page.getByText("Saved under")).toHaveCount(0)
  await expect(page.getByRole("radio", { name: /^Blue/ })).not.toBeChecked()
  await go(page, `#/questions/${DAYS}`)
  await expect(words(page)).toHaveValue("")
  await expect(status(page).getByText("Not confirmed yet")).toHaveCount(0)
  await expect(button(page, "Try again")).toHaveCount(0)
  await go(page, "#/questions")
  await expect(page.getByRole("heading", { level: 1, name: "Questions" })).toBeAttached()
  await expect(page.getByRole("list", { name: "Answered" })).toHaveCount(0)
  // The owner's number of waiting questions is 2.
  await expect(count(page).filter({ hasText: "2" })).toHaveCount(0)
  await go(page, "#/projects")
  await expect.poll(() => names(page)).toEqual(PLANNED)
  await expect(page.getByTestId("move-up")).toHaveCount(0)
  await expect(button(page, "Save")).toHaveCount(0)
  await expect(button(page, "Undo")).toHaveCount(0)
  await expect(page.getByTestId("order-status")).toHaveText("")
}

interface Event {
  name: string
  /** Whether the order is being edited when it comes. */
  editing: boolean
  run: (page: Page) => Promise<unknown>
}

const refused = (code: number) => {
  service.shut = code
  // No read can tell who is there now; the refusal alone has to do.
  service.unread = 500
}

const EVENTS: Event[] = [
  { name: "a state for another login", editing: true, run: (page) => (service.become("sam"), focus(page)) },
  { name: "a state with can_write false", editing: true, run: (page) => ((service.canWrite = false), focus(page)) },
  ...[401, 403].flatMap((code): Event[] => [
    { name: `${code} for the state`, editing: true, run: (page) => ((service.unread = code), focus(page)) },
    {
      name: `${code} for an answer`,
      editing: false,
      run: async (page) => {
        refused(code)
        await go(page, `#/questions/${COLOUR}`)
        await words(page).fill(MORE)
        await button(page, "Save answer").click()
      },
    },
    { name: `${code} for the order`, editing: true, run: (page) => (refused(code), button(page, "Save").click()) },
    { name: `${code} for an undo`, editing: false, run: (page) => (refused(code), button(page, "Undo").click()) },
    { name: `${code} for a retry`, editing: true, run: (page) => (refused(code), page.clock.runFor(1000)) },
  ]),
]

for (const event of EVENTS) {
  test(`after ${event.name} nothing of the former viewer is shown, sent or stored for the next`, async ({ app, page }) => {
    await page.clock.install()
    service.answerElsewhere(COLOUR, ["blue"], PRIVATE)
    service.saveElsewhere(FORMER)
    service.saveElsewhere(ORDERED)
    await app.open("#/projects")
    await expect.poll(() => names(page)).toEqual(ORDERED)
    await page.clock.pauseAt(Date.now() + 10_000)

    // An undo whose outcome is not known.
    service.fail = ["unsent", "unsent", "unsent", "unsent"]
    await button(page, "Undo").click()
    await expect.poll(async () => (await page.clock.runFor(1000), service.posts.length)).toBe(4)
    await expect(button(page, "Undo")).toBeEnabled()
    // A draft, sent, with its outcome unknown and a retry waiting.
    await go(page, `#/questions/${DAYS}`)
    await words(page).fill(DRAFT)
    service.fail = ["unsent"]
    await button(page, "Save answer").click()
    await expect(status(page)).toHaveText("Not confirmed yet")
    expect(service.posts).toHaveLength(5)
    await go(page, "#/projects")
    if (event.editing) {
      await button(page, "Change order").click()
      await button(page, "Move quarry up").click()
      await expect.poll(() => names(page)).toEqual(DRAFTED)
    }

    const reads = service.reads
    await event.run(page)
    await expect.poll(() => service.reads).toBeGreaterThan(reads)
    await nothingOfAlex(page)
    const sent = service.posts.length
    await page.clock.runFor(120_000)
    expect(service.posts).toHaveLength(sent)
    const alex = await kept(page, "alex")
    expect(alex.length).toBeGreaterThan(1)

    // The next viewer may write, and has nothing of the former one, also after a reload.
    service.shut = service.unread = null
    service.canWrite = true
    if (service.login !== "sam") service.become("sam")
    await focus(page)
    await nothingOfAlex(page)
    await page.reload()
    await nothingOfAlex(page)
    await go(page, `#/questions/${DAYS}`)
    await words(page).fill("Words of sam")
    await page.clock.runFor(120_000)
    expect(service.posts).toHaveLength(sent)
    expect(await kept(page, "alex")).toEqual(alex)

    // The former viewer is back: his drafts are there, the edit is closed and nothing went out by itself.
    service.become("alex")
    await focus(page)
    await expect(words(page)).toHaveValue(DRAFT)
    await expect(status(page)).toHaveText("Not confirmed yet")
    await expect(button(page, "Try again")).toBeEnabled()
    await go(page, `#/questions/${COLOUR}`)
    const answered = event.name.includes("for an answer")
    await expect(words(page)).toHaveValue(answered ? MORE : PRIVATE)
    if (!answered) await expect(page.getByTestId("your-answer")).toContainText(PRIVATE)
    await go(page, "#/projects")
    await expect.poll(() => names(page)).toEqual(ORDERED)
    await expect(page.getByTestId("move-up")).toHaveCount(0)
    await expect(button(page, "Change order")).toBeEnabled()
    expect(service.posts).toHaveLength(sent)
    await button(page, "Undo").click()
    await expect.poll(() => service.posts.length).toBe(sent + 1)
    expect(service.posts[sent]!.text).toBe(service.posts[0]!.text)
  })
}

test("the confirmation of a save that arrives under another login shows nothing", async ({ app, page }) => {
  await app.open(`#/questions/${COLOUR}`)
  await words(page).fill(PRIVATE)
  let release!: () => void
  service.gate = new Promise((done) => (release = done))
  await button(page, "Save answer").click()
  await expect.poll(() => service.posts.length).toBe(1)
  service.canWrite = false
  service.login = "visitor"
  await focus(page)
  const unseen = async () => {
    await expect(page.getByText("Saved under")).toHaveCount(0)
    await expect(words(page)).toHaveValue("")
    await expect(count(page)).toHaveCount(0)
    // Neither is it said that the question is not answered, or that no answer came.
    await expect(page.getByText(/Not answered yet|Taken after|No answer came by/)).toHaveCount(0)
  }
  await unseen()
  const reply = page.waitForResponse(/next\/api\/answer/)
  release()
  await reply
  await focus(page)
  await unseen()
  service.canWrite = true
  service.login = "alex"
  await focus(page)
  await expect(status(page)).toHaveText(SAVED)
})

// A refused save returns the keeper's wording while the static plan stays the same.
async function learnWording(app: App, page: Page) {
  await app.open(`#/questions/${COLOUR}`)
  await expect(button(page, "Signed in as alex")).toBeVisible()
  await words(page).fill("a dark one")
  const question = service.items.find((item) => item.key === COLOUR)!
  question.title = "Only the former login learned these words"
  await button(page, "Save answer").click()
  await expect(page.getByRole("heading", { level: 1 })).toHaveText(question.title)
  return question.title
}

const LEARNED_BY = "plangraph-ui.learned-by"
const STORED_QUESTION = `plangraph-ui.question:${COLOUR}`

for (const legacy of [false, true]) {
  test(`a reload holds back ${legacy ? "unowned" : "another login’s"} learned wording`, async ({ app, page }) => {
    await learnWording(app, page)
    if (legacy) await page.evaluate((key) => sessionStorage.removeItem(key), LEARNED_BY)
    let release!: () => void
    const after = new Promise<void>((done) => (release = done))
    service.become("sam")
    service.heldReads.push({ status: null, after })
    try {
      await page.reload()
      await expect(page.getByRole("heading", { level: 1 })).toHaveText(items().find((item) => item.key === COLOUR)!.title)
    } finally {
      release()
    }
    await expect(page.getByRole("button", { name: "Signed in as sam" })).toBeVisible()
    await expect(page.getByRole("heading", { level: 1 })).toHaveText(items().find((item) => item.key === COLOUR)!.title)
    expect(await page.evaluate((key) => sessionStorage.getItem(key), STORED_QUESTION)).toBeNull()
  })
}

for (const code of [401, 403]) {
  test(`a ${code} state drops the former login’s files and learned wording`, async ({ app, page }) => {
    const learned = await learnWording(app, page)
    // The login proxy also refuses the data files after the switch.
    await page.route("**/plan.json", (route) => route.fulfill({ status: code }))
    service.become("sam")
    service.unread = code
    await page.evaluate(() => dispatchEvent(new Event("focus")))
    await expect(page.getByRole("button", { name: "Signed in as alex" })).toHaveCount(0)
    await expect(page.getByRole("heading", { name: learned })).toHaveCount(0)
    await expect(page.getByTestId("question-view")).toHaveCount(0)
    await expect(page.getByText("plan.json could not be read.")).toBeVisible()
    expect(await page.evaluate((key) => sessionStorage.getItem(key), STORED_QUESTION)).toBeNull()
  })
}
