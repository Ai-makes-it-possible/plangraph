/** Only what has options to choose from is asked; the rest of the owner's items is left for later. */
import type { Page } from "@playwright/test"
import { item, plan, stamp, type FixtureItem } from "./support/fixtures.ts"
import { Stub } from "./support/owner.ts"
import { extra } from "./support/questions.ts"
import { expect, noSidewaysOverflow, openAgentRows, test, touchTargets } from "./support/test.ts"

const owner = { waits_on_operator: true }
const option = (id: string, label: string, consequence: string) => ({ id, label, consequence })
const STEPS = "At the gate\n1. Take the key from the office.\n2. Turn it twice.\n3. Hang the old key back.\n\nIn the office\n4. Write it down.\n5. Lock the drawer."
const WHOLE = ["Decision parts:", "No default: the old key stays in use.", "Ref: D-12", "Live: no"].join("\n")

const asked = (): FixtureItem[] => [
  item("harbour", "H-KEY", "open", "OPS", [], {
    ...owner,
    kind: "operator_task",
    wait: "task",
    title: "Fit the new gate key",
    description: `${STEPS}\n\n${WHOLE}`,
    choices: { options: [option("done", "Done", "The gate takes the new key."), option("later", "Later", "The old key stays in use.")], blocks: "the new lock" },
  }),
  item("harbour", "Q-BARE", "open", "OPS", [], {
    ...owner,
    kind: "question",
    title: "Which rope do we buy?",
    description: "The rope on the quay is worn.\n\nDecision parts:\nRecommended: hemp\nLive: no",
    choices: { options: [option("hemp", "Hemp", "Cheap."), option("nylon", "Nylon", "It lasts.")], blocks: "the moorings" },
  }),
]
const later = (): FixtureItem[] => [
  item("harbour", "PAINT", "open", "SIGNS", [], { title: "Paint the signs" }),
  item("harbour", "H-SIGN", "open", "SIGNS", ["PAINT"], { ...owner, kind: "question", title: "Where does the sign go?" }),
  item("harbour", "H-BELL", "in_review", "OPS", [], { ...owner, kind: "operator_task", wait: "task", title: "Ring the old bell once" }),
  item("harbour", "RULE-1", "open", "OPS", [], {
    ...owner,
    kind: "decision",
    title: "Boats are tied twice",
    choices: { options: [option("yes", "Yes", "Twice."), option("no", "No", "Once.")] },
  }),
]

let service: Stub

const open = async (file: FixtureItem[], app: { files: Record<string, unknown>; open: (hash: string) => Promise<void> }, page: Page, hash = "#/questions") => {
  app.files = { "plan.json": plan(file, extra), "groups.json": { schema: 1, groups: [] } }
  service = new Stub()
  service.items = structuredClone(file)
  await service.attach(page)
  await app.open(hash)
}
test.afterEach(() => {
  expect(service.wrong).toEqual([])
})

const row = (page: Page, key: string) => page.locator(`[data-testid="question"][data-key="harbour:${key}"]`)
const count = (page: Page) => page.getByTestId("question-count").filter({ visible: true })
const fold = (page: Page) => page.getByRole("button", { name: /^Yours later/ })
/** The classes that paint something red. */
const red = (page: Page) => page.locator("main .text-destructive, main .bg-destructive, main .border-destructive")

test("the rest stands folded as yours later, with one reason each and no red mark; a rule stands nowhere", async ({ app, page }) => {
  await open([...asked(), ...later()], app, page)
  await expect(page.getByTestId("waiting-count")).toHaveText("1 question and 1 task wait for you")
  await expect(count(page)).toHaveText("2")
  await expect(fold(page)).toHaveText("Yours later (2)")
  await expect(fold(page)).toHaveAttribute("aria-expanded", "false")
  await expect(row(page, "H-SIGN")).toHaveCount(0)
  await fold(page).click()
  const rows = page.getByRole("list", { name: "Yours later" }).getByTestId("question")
  await expect(rows).toHaveCount(2)
  await expect(row(page, "H-SIGN").locator("a > span")).toHaveText(["Where does the sign go?", "harbourharbour:H-SIGN", "Waits for Paint the signs"])
  await expect(row(page, "H-BELL").getByTestId("reason")).toHaveText("In review")
  await expect(red(page)).toHaveCount(0)
  await expect(page.getByText("Boats are tied twice")).toHaveCount(0)
  await expect(page.getByText(/Not ready to answer/)).toHaveCount(0)
  await noSidewaysOverflow(page)
  await touchTargets(page)
})

test("a task without options offers no Done, and what is not asked yet still takes the owner's words", async ({ app, page }) => {
  const record = item("harbour", "D-REC", "open", "OPS", [], { ...owner, kind: "decision", title: "Which harbour first" })
  await open([...asked(), ...later(), record], app, page)
  for (const [key, reason] of [["H-BELL", "In review."], ["H-SIGN", "Waits for Paint the signs."]]) {
    await app.open(`#/questions/harbour:${key}`)
    await expect(page.getByTestId("later-reason")).toHaveText(reason!)
    for (const role of ["radio", "checkbox"] as const) await expect(page.getByRole(role)).toHaveCount(0)
    await expect(page.getByText("Done", { exact: true })).toHaveCount(0)
    await expect(page.getByTestId("otherwise")).toHaveCount(0)
    await expect(page.getByTestId("unsaid")).toHaveCount(0)
    await expect(page.getByText("Not answered yet")).toHaveCount(0)
    await expect(page.getByRole("button", { name: "Save answer" })).toBeDisabled()
    await expect(red(page)).toHaveCount(0)
    await noSidewaysOverflow(page)
    await touchTargets(page)
    await page.getByLabel("In your own words").fill(`words for ${key}`)
    await page.getByRole("button", { name: "Save answer" }).click()
    await expect(page.getByTestId("answer-status")).toContainText("Saved under your login")
    await expect(page.getByTestId("your-answer")).toHaveText(`Your answer: words for ${key}`)
    await expect(page.getByTestId("later-reason")).toHaveCount(0)
  }
  expect(service.posts.map((p) => p.body)).toMatchObject([
    { key: "harbour:H-BELL", options: [], text: "words for H-BELL" },
    { key: "harbour:H-SIGN", options: [], text: "words for H-SIGN" },
  ])
  await app.open("#/questions")
  await expect(page.getByRole("list", { name: "Answered" }).getByTestId("question")).toHaveCount(2)
  await expect(count(page)).toHaveText("2")
  await app.open("#/questions/harbour:D-REC")
  await expect(page.getByTestId("question-view")).toContainText("Not asked yet.")
  await expect(page.getByRole("textbox")).toHaveCount(0)
  await app.open("#/project/harbour?open=other&phase=OPS&item=H-BELL")
  await expect(page.getByTestId("details")).toContainText("Ring the old bell once")
  await expect(page.getByTestId("details").getByRole("link", { name: "waits for the owner" })).toHaveCount(0)
  // An answer "done" that was saved before still reads so.
  service.answerElsewhere("harbour:H-BELL", ["done"])
  await page.evaluate(() => dispatchEvent(new Event("focus")))
  await app.open("#/questions/harbour:H-BELL")
  await expect(page.getByTestId("your-answer")).toHaveText("Your answer: Done")
})

test("a later item with a deadline says, for a day after it, what happens without an answer", async ({ app, page }) => {
  const dated = (id: string, description: string, choices: object) =>
    item("harbour", id, "open", "SIGNS", ["PAINT"], { ...owner, kind: "question", title: `Question ${id}`, description, choices: { deadline: "2099-01-01", ...choices } })
  const taken = dated("H-TAKEN", "", { options: [option("hemp", "Hemp", "Cheap.")], default: "hemp" })
  const none = dated("H-NONE", "Decision parts:\nNo default: the sign stays in the shed.\nLive: no", { options: [] })
  await open([...later(), taken, none], app, page)
  for (const [key, then] of [["H-TAKEN", "this is taken: Hemp."], ["H-NONE", ": the sign stays in the shed."]]) {
    await app.open(`#/questions/harbour:${key}`)
    await expect(page.getByTestId("later-reason")).toHaveText("Waits for Paint the signs.")
    for (const role of ["radio", "checkbox"] as const) await expect(page.getByRole(role)).toHaveCount(0)
    await page.getByLabel("Later, remind me on").fill("2099-05-04")
    const sentence = then!.startsWith(":") ? `Without your answer${then}` : `Without your answer ${then}`
    await expect(page.getByTestId("deadline-before")).toHaveText(`The deadline is 2099-01-01, before that day. ${sentence}`)
  }
})

test("the text of a waiting question stands open above the answers; once answered it is folded", async ({ app, page }) => {
  await open(asked(), app, page, "#/questions/harbour:Q-BARE")
  const text = page.getByTestId("question-text")
  await expect(text).toHaveText("The rope on the quay is worn.")
  await expect(text).toBeVisible()
  expect((await text.boundingBox())!.y).toBeLessThan((await page.getByRole("radio").first().boundingBox())!.y)
  await expect(page.getByText("Full description")).toHaveCount(0)
  await page.getByRole("radio", { name: /^Hemp/ }).click()
  await page.getByRole("button", { name: "Save answer" }).click()
  await expect(page.getByTestId("answer-status")).toContainText("Saved under your login")
  await expect(text).toHaveCount(0)
  await expect(page.getByText("Full description")).toBeVisible()
})

/** The keeper takes the options of a question away; the plan file still has them. */
const takeOptions = (key: string) => {
  service.items.find((i) => i.key === key)!.choices = null
}

test("a saved answer is shown also when the question has lost its options under a new draft", async ({ app, page }) => {
  await open(asked(), app, page, "#/questions/harbour:Q-BARE")
  await page.getByRole("radio", { name: /^Hemp/ }).click()
  await page.getByRole("button", { name: "Save answer" }).click()
  await expect(page.getByTestId("your-answer")).toHaveText("Your answer: Hemp")
  takeOptions("harbour:Q-BARE")
  await page.getByLabel("In your own words").fill("after all, neither")
  await page.getByRole("button", { name: "Save answer" }).click()
  for (const again of [false, true]) {
    if (again) await page.reload()
    await expect(page.getByTestId("answer-status")).toContainText("The question has changed.")
    await expect(page.getByTestId("your-answer")).toHaveText("Your answer: Hemp")
    await expect(page.getByLabel("In your own words")).toHaveValue("after all, neither")
    await expect(page.getByRole("radio")).toHaveCount(0)
  }
  await page.getByRole("button", { name: "Save answer" }).click()
  await expect(page.getByTestId("your-answer")).toHaveText("Your answer: after all, neither")
})

test("after a changed question the red number, the menu, the details and the page Now read the newer item", async ({ app, page }) => {
  app.files["agents.json"] = {
    generated_at: stamp(60),
    hosts: [{ host: "host-one", readable: true, collected_at: stamp(60), agents: [{ host: "host-one", name: "w1", item: "harbour:Q-BARE", state: "working" }] }],
  }
  const agents = app.files["agents.json"]
  await open(asked(), app, page, "#/questions/harbour:Q-BARE")
  app.files["agents.json"] = agents
  await app.open("#/questions/harbour:Q-BARE")
  const needs = page.getByTestId("needs").first()
  const marks = page.getByRole("link", { name: "waits for the owner" })
  await expect(count(page)).toHaveText("2")
  await page.getByRole("radio", { name: /^Hemp/ }).click()
  takeOptions("harbour:Q-BARE")
  await page.getByRole("button", { name: "Save answer" }).click()
  await expect(page.getByTestId("answer-status")).toContainText("The question has changed.")
  await expect(count(page)).toHaveText("1")
  await page.evaluate(() => void (location.hash = "#/now"))
  await expect(page.getByRole("heading", { name: "Now", exact: true })).toBeVisible()
  await openAgentRows(page)
  await expect(page.getByTestId("run").getByText(/^w1 · Agent$/).filter({ visible: true })).toBeVisible()
  await expect(marks).toHaveCount(0)
  await page.evaluate(() => void (location.hash = "#/project/harbour?open=other&phase=OPS&item=Q-BARE"))
  await expect(page.getByTestId("details")).toContainText("Which rope do we buy?")
  await expect(page.getByTestId("details").getByRole("link", { name: "waits for the owner" })).toHaveCount(0)
  await expect(needs).toContainText("1")
})

test("a check that is newer than the clock of the page is read when a newer question brings it", async ({ app, page }) => {
  await page.clock.install()
  await open(asked(), app, page, "#/questions/harbour:Q-BARE")
  await expect(page.getByTestId("checked")).toHaveText("Not checked in the running system.")
  await page.clock.fastForward(30_000)
  const now = await page.evaluate(() => new Date().toISOString())
  const bare = service.items.find((i) => i.key === "harbour:Q-BARE")!
  bare.description = String(bare.description).replace("Live: no", `Live: read ${now} the store`)
  await page.getByRole("radio", { name: /^Hemp/ }).click()
  await page.getByRole("button", { name: "Save answer" }).click()
  await expect(page.getByTestId("answer-status")).toContainText("The question has changed.")
  await expect(page.getByTestId("checked")).toHaveText("Checked just now: the store")
  await expect(page.getByTestId("unsaid")).toHaveText("This question does not name a reference.")
})

test("a rule is not waited for: not in what a question blocks, not in the details", async ({ app, page }) => {
  const behind = [
    item("harbour", "RULE-2", "open", "OPS", ["Q-BARE"], { kind: "decision", title: "Ropes are checked monthly" }),
    item("harbour", "COIL", "open", "OPS", ["RULE-2", "Q-BARE"], { title: "Coil the new rope" }),
  ]
  await open([...asked(), ...behind], app, page, "#/questions/harbour:Q-BARE")
  await expect(page.getByTestId("blocks").getByRole("link")).toHaveText([/Coil the new rope/])
  await expect(page.getByTestId("blocks")).toContainText("Blocks 1 item")
  await app.open("#/project/harbour?open=other&phase=OPS&item=COIL")
  const details = page.getByTestId("details")
  await expect(details.locator('[data-testid="waits"]')).toContainText("Which rope do we buy?")
  await expect(details.locator('[data-testid="waits"]')).not.toContainText("Ropes are checked monthly")
  await app.open("#/project/harbour?open=other&phase=OPS&item=Q-BARE")
  await expect(details.locator('[data-testid="needed-by"]')).toContainText("Coil the new rope")
  await expect(details.locator('[data-testid="needed-by"]')).not.toContainText("Ropes are checked monthly")
})

test("work by hand: the steps stand open as a list, and the options are all there is to choose", async ({ app, page }) => {
  await open(asked(), app, page, "#/questions/harbour:H-KEY")
  const task = page.getByTestId("question-text")
  await expect(task).toContainText("At the gate")
  await expect(task).toContainText("In the office")
  await expect(task.getByRole("list").first().getByRole("listitem")).toHaveText(["Take the key from the office.", "Turn it twice.", "Hang the old key back."])
  // The numbers are those of the text, also after the heading.
  await expect(task.getByRole("list").nth(1)).toHaveAttribute("start", "4")
  await expect(task.getByRole("list").nth(1).getByRole("listitem")).toHaveText(["Write it down.", "Lock the drawer."])
  await expect(page.getByText("Full description")).toHaveCount(0)
  await expect(page.getByRole("radio")).toHaveCount(2)
  await expect(page.getByRole("checkbox")).toHaveCount(0)
  await expect(page.getByTestId("unsaid")).toHaveCount(0)
  await noSidewaysOverflow(page)
  await touchTargets(page)
  await page.getByRole("radio", { name: /^Later/ }).click()
  await page.getByRole("button", { name: "Save answer" }).click()
  await expect(page.getByTestId("answer-status")).toContainText("Saved under your login")
  expect(service.posts.map((p) => p.body)).toMatchObject([{ key: "harbour:H-KEY", options: ["later"] }])
})

test("a question that lacks a part says which, and is answered all the same", async ({ app, page }) => {
  await open(asked(), app, page, "#/questions/harbour:Q-BARE")
  await expect(page.getByTestId("unsaid")).toHaveText("This question does not name a reference.")
  await page.getByRole("radio", { name: /^Hemp/ }).click()
  await page.getByRole("button", { name: "Save answer" }).click()
  await expect(page.getByTestId("answer-status")).toContainText("Saved under your login")
  await noSidewaysOverflow(page)
})

test("an empty page says that nothing waits, and how much is yours later", async ({ app, page }) => {
  await open(later(), app, page)
  await expect(page.getByText("Nothing waits for your answer.")).toBeVisible()
  await expect(fold(page)).toHaveText("Yours later (2)")
  await expect(page.getByTestId("question")).toHaveCount(0)
  await expect(page.getByTestId("waiting-count")).toHaveCount(0)
  await noSidewaysOverflow(page)
  await touchTargets(page)
})
