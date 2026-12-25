/** How far a saved answer got to the session that asked, in Questions and in History. */
import { plan } from "./support/fixtures.ts"
import { Stub } from "./support/owner.ts"
import { extra, items } from "./support/questions.ts"
import { expect, noSidewaysOverflow, test } from "./support/test.ts"

const KEY = "harbour:Q-COLOUR"
const AT = "2030-01-02T10:06:00Z"
const WHEN = "2030-01-02 10:06 UTC"
const STATES = [
  { state: "saved", words: "Saved" },
  { state: "delivered", to: "writer", at: AT, words: `Delivered to writer at ${WHEN}` },
  { state: "taken", to: "writer", at: AT, words: `Taken at ${WHEN}` },
  { state: "overseer", words: "Nobody has taken it yet, the overseer was told" },
]

for (const { words, ...state } of STATES) {
  test(`an answer that is ${state.state} says so in the list, on the item and in History`, async ({ app, page }) => {
    const file = items()
    app.files = { "plan.json": plan(file, extra), "groups.json": { schema: 1, groups: [] } }
    const service = new Stub()
    service.items = structuredClone(file)
    const { seq } = service.answerElsewhere(KEY, ["green"])
    service.sent = { [KEY]: { seq, ...state } }
    await service.attach(page)

    await app.open("#/questions")
    await expect(page.getByRole("list", { name: "Answered", exact: true })).toContainText(words)
    await noSidewaysOverflow(page)

    await app.open(`#/questions/${KEY}`)
    await expect(page.getByTestId("question-view").getByTestId("delivery")).toHaveText(words)
    await noSidewaysOverflow(page)

    await app.open("#/questions/history")
    await expect(page.getByRole("list", { name: "History" }).getByTestId("delivery")).toHaveText(words)
    await noSidewaysOverflow(page)
    expect(service.wrong).toEqual([])
  })
}

for (const state of STATES.filter((each) => each.state !== "taken")) {
  test(`a take by the named session is said over ${state.state} in the list, on the item and in History`, async ({ app, page }) => {
    const file = items()
    app.files = { "plan.json": plan(file, extra), "groups.json": { schema: 1, groups: [] } }
    const service = new Stub()
    service.items = structuredClone(file)
    const { seq } = service.answerElsewhere(KEY, ["green"], "", { delivery: "confirmed", taken_at: "2030-01-02T10:09:00Z" })
    service.sent = { [KEY]: { seq, state: state.state, to: state.to, at: state.at } }
    await service.attach(page)
    const words = "Taken by desk, 2030-01-02 10:09 UTC"

    await app.open("#/questions")
    await expect(page.getByRole("list", { name: "Answered", exact: true })).toContainText("Taken by desk")

    await app.open(`#/questions/${KEY}`)
    await expect(page.getByTestId("question-view").getByTestId("delivery")).toHaveText(words)

    await app.open("#/questions/history")
    await expect(page.getByRole("list", { name: "History" }).getByTestId("delivery")).toHaveText(words)
    expect(service.wrong).toEqual([])
  })
}
