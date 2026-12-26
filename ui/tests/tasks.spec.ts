/** Tasks on the page Questions: what can be done now, with its guide. */
import type { Locator, Page } from "@playwright/test"
import { item, plan } from "./support/fixtures.ts"
import { Stub } from "./support/owner.ts"
import { expect, noSidewaysOverflow, test, touchTargets } from "./support/test.ts"

const NO_GUIDE = "No guide yet; the session that asked has to write it."
const TIDE = 'tide --set "high water" && echo <b>OK</b>'
const owner = { waits_on_operator: true }
const task = { ...owner, kind: "operator_task", wait: "task" }
const guide = [
  "Two settings slow the boats. It takes about 5 minutes.",
  "",
  "1. Open the terminal and paste this as one line:",
  "",
  TIDE,
  "",
  "2. Run `gate open --fully`. It worked when the last word is OK.",
  "",
  "Decision parts:",
  "No default: the boats stay slow.",
].join("\n")
const items = () => [
  item("harbour", "T-GUIDE", "open", "OPS", [], { ...task, title: "Set the tide clock", description: guide, created_at: "2030-01-01T00:00:00Z" }),
  item("harbour", "T-BARE", "open", "OPS", [], { ...task, title: "Fit the new gate key", description: "The old one is in the drawer.", created_at: "2030-01-02T00:00:00Z" }),
  item("harbour", "T-WAIT", "open", "OPS", ["PAINT"], { ...task, title: "Hang the sign" }),
  item("harbour", "PAINT", "open", "OPS", [], { title: "Paint the sign" }),
  item("orchard", "Q-PICK", "open", null, [], {
    ...owner,
    kind: "question",
    wait: "answer",
    title: "Which tree first?",
    choices: { options: [{ id: "pear", label: "Pear", consequence: "Early." }, { id: "plum", label: "Plum", consequence: "Late." }] },
  }),
]

let service: Stub

test.beforeEach(async ({ app, page }) => {
  const file = items()
  app.files = { "plan.json": plan(file), "groups.json": { schema: 1, groups: [] } }
  service = new Stub()
  service.items = structuredClone(file)
  await service.attach(page)
})
test.afterEach(() => {
  expect(service.wrong).toEqual([])
})

const rows = (page: Page) => page.getByRole("list", { name: "Waiting for your answer" }).getByTestId("question")
const keys = (page: Page) => rows(page).evaluateAll((all) => all.map((row) => row.getAttribute("data-key")).sort())
const show = (page: Page, name: string) => page.getByRole("group", { name: "Show" }).getByRole("button", { name: new RegExp(`^${name}`) })
const badge = (page: Page) => page.getByTestId("question-count").filter({ visible: true })
const unguided = (page: Page) => page.getByRole("button", { name: /^Tasks without a guide yet/ })
const bare = (page: Page) => page.getByRole("list", { name: "Tasks without a guide yet" }).getByTestId("question")

test("questions and tasks are two filters of one list, and the menu counts what can be done now", async ({ app, page }) => {
  await app.open("#/questions")
  await expect(badge(page)).toHaveText("2")
  await expect(page.getByTestId("waiting-count")).toHaveText("1 question and 1 task wait for you")
  await expect(page.getByTestId("unguided-count")).toHaveText("1 more task has no guide yet")
  await expect(page.getByRole("group", { name: "Show" }).getByRole("button")).toHaveText(["All 2", "Questions 1", "Tasks 1"])
  await expect(page.getByRole("group", { name: "Project" }).getByRole("button")).toHaveText([/^harbour\s*1$/, /^orchard\s*1$/])
  expect(await keys(page)).toEqual(["harbour:T-GUIDE", "orchard:Q-PICK"])
  await expect(page.getByTestId("no-guide")).toHaveCount(0)
  await expect(unguided(page)).toHaveAttribute("aria-expanded", "false")
  const top = async (of: Locator) => (await of.boundingBox())!.y
  const list = page.getByRole("list", { name: "Waiting for your answer" })
  expect(await top(unguided(page))).toBeGreaterThan(await top(list))
  expect(await top(page.getByRole("button", { name: /^Yours later/ }))).toBeGreaterThan(await top(unguided(page)))
  await unguided(page).press("Enter")
  await expect(bare(page)).toHaveCount(1)
  await expect(bare(page).getByTestId("no-guide")).toHaveText(NO_GUIDE)

  await show(page, "Tasks").click()
  await expect(show(page, "Tasks")).toHaveAttribute("aria-pressed", "true")
  expect(await keys(page)).toEqual(["harbour:T-GUIDE"])
  await expect(bare(page)).toHaveCount(1)
  await expect(badge(page)).toHaveText("2")
  await show(page, "Questions").press("Enter")
  expect(await keys(page)).toEqual(["orchard:Q-PICK"])
  await expect(unguided(page)).toHaveCount(0)
  await show(page, "All").click()
  const orchard = page.getByRole("group", { name: "Project" }).getByRole("button", { name: /^orchard/ })
  await orchard.click()
  await expect(unguided(page)).toHaveCount(0)
  await orchard.click()
  await bare(page).getByRole("link").click()
  await page.getByRole("link", { name: "All questions" }).click()
  await expect(bare(page).getByRole("link")).toBeFocused()

  await page.getByRole("button", { name: /^Yours later/ }).click()
  const later = page.getByRole("list", { name: "Yours later" }).getByTestId("question")
  await expect(later).toHaveCount(1)
  await expect(later.getByTestId("reason")).toHaveText("Waits for Paint the sign")
  await noSidewaysOverflow(page)
  await touchTargets(page)
})

test("a task shows its steps, what it takes, and a button that copies exactly each command", async ({ app, page, context }) => {
  await context.grantPermissions(["clipboard-read", "clipboard-write"])
  await app.open("#/questions/harbour:T-GUIDE")
  const summary = page.getByTestId("guide-summary")
  await expect(summary).toHaveText("Takes about 5 minutes.")
  const steps = page.getByTestId("question-text").getByRole("listitem")
  await expect(steps).toHaveCount(2)
  await expect(steps.nth(1)).toContainText("It worked when the last word is OK.")
  await expect(page.getByText("It worked when the last word is OK.")).toHaveCount(1)
  const commands = page.getByTestId("command")
  await expect(commands.locator("code")).toHaveText([TIDE, "gate open --fully"])
  await expect(page.locator("main b")).toHaveCount(0)
  const clipboard = () => page.evaluate(() => navigator.clipboard.readText())
  await commands.first().getByRole("button", { name: "Copy" }).click()
  await expect(commands.first().getByRole("button")).toHaveText("Copied")
  expect(await clipboard()).toBe(TIDE)
  await commands.nth(1).getByRole("button").press("Enter")
  await expect(commands.nth(1).getByRole("button")).toHaveText("Copied")
  expect(await clipboard()).toBe("gate open --fully")
  await expect(page.getByTestId("no-guide")).toHaveCount(0)
  await noSidewaysOverflow(page)
  await touchTargets(page)
})

test("without a clipboard a command is selected to be copied by hand", async ({ app, page }) => {
  await page.addInitScript(() => Object.defineProperty(navigator, "clipboard", { value: undefined }))
  await app.open("#/questions/harbour:T-GUIDE")
  const first = page.getByTestId("command").first()
  await first.getByRole("button").click()
  await expect(first).toContainText("Select the text and copy it.")
  await expect(first.getByRole("button")).toHaveText("Copy")
  expect(await page.evaluate(() => getSelection()!.toString())).toBe(TIDE)
})

test("a task without a guide says so and still takes words", async ({ app, page }) => {
  await app.open("#/questions/harbour:T-BARE")
  await expect(page.getByTestId("no-guide")).toHaveText(NO_GUIDE)
  await expect(page.getByTestId("unsaid")).toHaveCount(0)
  await expect(badge(page)).toHaveText("2")
  await page.getByLabel("In your own words").fill("done on Monday")
  await page.getByRole("button", { name: "Save answer" }).click()
  await expect(page.getByTestId("your-answer")).toHaveText("Your answer: done on Monday")
  await expect(badge(page)).toHaveText("2")
  await app.open("#/questions")
  await expect(page.getByRole("list", { name: "Answered" }).getByTestId("question")).toHaveCount(1)
  await expect(unguided(page)).toHaveCount(0)
  await expect(page.getByTestId("unguided-count")).toHaveCount(0)
})

test("with only tasks without a guide nothing waits, and no box stands where nothing is left for it", async ({ app, page }) => {
  const file = [
    item("harbour", "T-BARE", "open", "OPS", [], { ...task, title: "Fit the new gate key" }),
    item("harbour", "T-STEPS", "claimed", "OPS", ["PAINT"], { ...task, title: "Hang the sign", description: "1. Hang it. It worked when it holds.\n2. Step back." }),
    item("harbour", "PAINT", "open", "OPS", [], { title: "Paint the sign" }),
    item("harbour", "T-DONE", "done", "OPS", [], { ...task, operator: true, title: "Fit the lamp", description: "Fit the lamp. It worked when the lamp is lit." }),
  ]
  app.files = { "plan.json": plan(file), "groups.json": { schema: 1, groups: [] } }
  service.items = structuredClone(file)
  await app.open("#/questions")
  await expect(page.getByText("Nothing waits for your answer. 1 task has no guide yet.")).toBeVisible()
  await expect(badge(page)).toHaveText("0")
  await app.open("#/questions/harbour:T-STEPS")
  // The text is folded; the sentence stands in it and nowhere else.
  await expect(page.getByText("It worked when it holds.")).toHaveCount(1)
  await expect(page.getByTestId("guide-summary")).toHaveCount(0)
  // A closed task still says the sentence that was taken out of its text.
  await app.open("#/questions/harbour:T-DONE")
  await expect(page.getByTestId("guide-summary")).toHaveText("It worked when the lamp is lit.")
  await expect(page.getByTestId("question-text")).toHaveText("Fit the lamp.")
})

test("a fenced block is copied as it stands; with lines that begin with a dollar only those are commands", async ({ app, page, context }) => {
  await context.grantPermissions(["clipboard-read", "clipboard-write"])
  const description = "1. Put in:\n```\n  first: 1\n\n    second: 2\n```\n2. Then look:\n```\n$ gate status\ngate is <b>open</b>\n```"
  const file = [item("harbour", "T-FENCE", "open", "OPS", [], { ...task, title: "Set the gate", description })]
  app.files = { "plan.json": plan(file), "groups.json": { schema: 1, groups: [] } }
  service.items = structuredClone(file)
  await app.open("#/questions/harbour:T-FENCE")
  const commands = page.getByTestId("command")
  await expect(commands).toHaveCount(2)
  const clipboard = () => page.evaluate(() => navigator.clipboard.readText())
  await commands.first().getByRole("button").click()
  await expect.poll(clipboard).toBe("  first: 1\n\n    second: 2")
  await commands.nth(1).getByRole("button").click()
  await expect.poll(clipboard).toBe("gate status")
  await expect(page.getByTestId("output")).toHaveText("gate is <b>open</b>")
  await expect(page.locator("main b")).toHaveCount(0)
  await noSidewaysOverflow(page)
  await touchTargets(page)
})
