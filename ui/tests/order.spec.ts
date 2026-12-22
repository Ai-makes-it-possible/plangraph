import type { Page } from "@playwright/test"
import { item, plan } from "./support/fixtures.ts"
import { Stub } from "./support/owner.ts"
import { expect, noSidewaysOverflow, test, touchTargets } from "./support/test.ts"

const items = [
  item("alpha", "A-1", "open", "SCREENS"),
  item("field-notes", "F-1", "open", "NOTES"),
  item("harbour", "H-1", "open", "H"),
  item("harbour", "H-2", "open", "H"),
  item("secret", "S-1", "open", "S"),
  item("paper-trail", "P-1", "done", "PAPER"),
]
const groups = {
  schema: 1,
  groups: [],
  projects: [
    { project: "field-notes", order: 1, paused: "waits for a part" },
    { project: "secret", order: 2, hidden: true },
  ],
}
/** The order of the groups file, and the whole list that a save sends from it. */
const START = ["field-notes", "harbour", "alpha"]
const WHOLE = ["field-notes", "secret", "harbour", "alpha", "paper-trail"]
const SAVED = "Saved under your login, alex, 2030-01-02 10:00 UTC"

let service: Stub

test.beforeEach(async ({ app, page }) => {
  app.files = { "plan.json": plan(items), "groups.json": groups }
  service = new Stub()
  // The start value of the service differs from the groups file.
  service.order.order = ["alpha", "harbour"]
  await service.attach(page)
})
test.afterEach(() => {
  expect(service.wrong).toEqual([])
})

const names = (page: Page) =>
  page.getByRole("table", { name: "Projects", exact: true }).getByTestId("project-row").evaluateAll((rows) => rows.map((r) => r.getAttribute("data-project")))
const button = (page: Page, name: string) => page.getByRole("button", { name, exact: true })
const edit = async (page: Page) => button(page, "Change order").click()
const up = (page: Page, name: string) => button(page, `Move ${name} up`).click()
const status = (page: Page) => page.getByTestId("order-status")
const bodies = () => service.posts.map((p) => p.body)
/** The window gets the focus and the page has its answer to the read. */
const focus = async (page: Page) => {
  const read = page.waitForResponse(/next\/api\/state/)
  await page.evaluate(() => dispatchEvent(new Event("focus")))
  await read
}

test("until an order is saved the groups file orders the list, and nothing moves outside the edit mode", async ({ app, page }) => {
  await app.open()
  await expect(button(page, "Change order")).toBeVisible()
  expect(await names(page)).toEqual(START)
  await expect(page.getByTestId("drag")).toHaveCount(0)
  await expect(page.getByTestId("move-up")).toHaveCount(0)
  await expect(page.locator("[draggable=true]")).toHaveCount(0)
  await expect(button(page, "Undo")).toHaveCount(0)
  await expect(page.getByText("Saved")).toHaveCount(0)
})

test("save by button, with hidden and finished projects in what is sent", async ({ app, page }) => {
  await app.open()
  await edit(page)
  await expect(button(page, "Move field-notes up")).toBeDisabled()
  await expect(button(page, "Move alpha down")).toBeDisabled()
  await up(page, "alpha")
  await up(page, "alpha")
  expect(await names(page)).toEqual(["alpha", "field-notes", "harbour"])
  // The mark of the groups file stays with the project wherever it is moved.
  await expect(page.locator('[data-project="field-notes"]').getByTestId("paused")).toHaveText("paused, waits for a part")
  await noSidewaysOverflow(page)
  await touchTargets(page)
  await button(page, "Save").click()
  await expect(status(page)).toHaveText(SAVED)
  await expect(button(page, "Change order")).toBeVisible()
  expect(await names(page)).toEqual(["alpha", "field-notes", "harbour"])
  expect(bodies()).toEqual([
    { request_id: expect.any(String), order: ["alpha", ...WHOLE.filter((n) => n !== "alpha")], replaces: 0 },
  ])
  await expect(page.locator('[data-project="field-notes"]').getByTestId("paused")).toBeVisible()
  await expect(page.getByText(/approved|signed/i)).toHaveCount(0)
  await page.reload()
  await expect(status(page)).toHaveText(SAVED)
  expect(await names(page)).toEqual(["alpha", "field-notes", "harbour"])
})

test("save by pointer on the handle", async ({ app, page }) => {
  await app.open()
  await edit(page)
  const handle = page.locator('[data-project="alpha"]').getByTestId("drag")
  const from = (await handle.boundingBox())!
  const to = (await page.locator('[data-project="field-notes"]').boundingBox())!
  await page.mouse.move(from.x + from.width / 2, from.y + from.height / 2)
  await page.mouse.down()
  await page.mouse.move(from.x + from.width / 2, to.y + to.height / 4, { steps: 12 })
  await page.mouse.up()
  expect(await names(page)).toEqual(["alpha", "field-notes", "harbour"])
  // Once let go, the pointer moves nothing.
  await page.mouse.move(from.x + from.width / 2, from.y + from.height / 2, { steps: 4 })
  expect(await names(page)).toEqual(["alpha", "field-notes", "harbour"])
  await button(page, "Save").click()
  await expect(status(page)).toHaveText(SAVED)
  expect(bodies()[0]!.order).toEqual(["alpha", "field-notes", "secret", "harbour", "paper-trail"])
})

test("save by keyboard alone", async ({ app, page }) => {
  await app.open()
  await button(page, "Change order").focus()
  await page.keyboard.press("Enter")
  await button(page, "Move alpha up").focus()
  await page.keyboard.press("Enter")
  // The focus stays with the moved project.
  await expect(button(page, "Move alpha up")).toBeFocused()
  await page.keyboard.press("Enter")
  await expect(button(page, "Move alpha down")).toBeFocused()
  await button(page, "Save").focus()
  await page.keyboard.press("Enter")
  await expect(status(page)).toHaveText(SAVED)
  expect(await names(page)).toEqual(["alpha", "field-notes", "harbour"])
})

test("Cancel drops the draft and sends nothing", async ({ app, page }) => {
  await app.open()
  await edit(page)
  await up(page, "alpha")
  await button(page, "Cancel").click()
  expect(await names(page)).toEqual(START)
  await expect(page.getByTestId("move-up")).toHaveCount(0)
  expect(service.posts).toEqual([])
})

test("Saved appears only after the service has answered", async ({ app, page }) => {
  let release!: () => void
  service.gate = new Promise((done) => (release = done))
  await app.open()
  await edit(page)
  await up(page, "alpha")
  await button(page, "Save").click()
  await expect(status(page)).toHaveText("Saving…")
  await expect(button(page, "Save")).toBeDisabled()
  await expect(button(page, "Cancel")).toBeDisabled()
  await expect(button(page, "Move alpha up")).toBeDisabled()
  await expect(page.getByText("Saved under")).toHaveCount(0)
  release()
  await expect(status(page)).toHaveText(SAVED)
})

test("Not saved keeps the new order; the same draft repeats its request and a changed one does not", async ({ app, page }) => {
  service.fail = ["refuse", "refuse"]
  await app.open()
  await edit(page)
  await up(page, "alpha")
  await button(page, "Save").click()
  await expect(status(page)).toHaveText("Not saved: the keeper refused")
  expect(await names(page)).toEqual(["field-notes", "alpha", "harbour"])
  await button(page, "Save").click()
  await expect.poll(() => service.posts.length).toBe(2)
  await expect(status(page)).toHaveText("Not saved: the keeper refused")
  expect(service.posts[1]!.text).toBe(service.posts[0]!.text)
  await up(page, "alpha")
  await button(page, "Save").click()
  await expect(status(page)).toHaveText(SAVED)
  expect(bodies()[2]!.request_id).not.toBe(bodies()[0]!.request_id)
})

test("a lost reply is Not confirmed yet until the identical request finds it", async ({ app, page }) => {
  service.fail = ["lost"]
  await app.open()
  await edit(page)
  await up(page, "alpha")
  await button(page, "Save").click()
  await expect(status(page)).toContainText("Not confirmed yet")
  await expect(status(page)).toHaveText(SAVED)
  expect(service.posts).toHaveLength(2)
  expect(service.posts[1]!.text).toBe(service.posts[0]!.text)
})

test("after 3 repeats it stays Not confirmed yet, and Save sends the same request again", async ({ app, page }) => {
  service.fail = ["unsent", "unsent", "unsent", "unsent"]
  await app.open()
  await edit(page)
  await up(page, "alpha")
  await button(page, "Save").click()
  await expect(button(page, "Save")).toBeEnabled({ timeout: 15_000 })
  await expect(status(page)).toHaveText("Not confirmed yet")
  expect(service.posts).toHaveLength(4)
  expect(new Set(service.posts.map((p) => p.text)).size).toBe(1)
  expect(await names(page)).toEqual(["field-notes", "alpha", "harbour"])
  await button(page, "Save").click()
  await expect(status(page)).toHaveText(SAVED)
  expect(service.posts[4]!.text).toBe(service.posts[0]!.text)
})

test("a newer order is shown with name and time, and his is applied only on a yes", async ({ app, page }) => {
  await app.open()
  await edit(page)
  await up(page, "alpha")
  const newer = service.saveElsewhere(["harbour", "alpha", "field-notes"])
  await button(page, "Save").click()
  await expect(status(page)).toContainText("A newer order is in force.")
  await expect(status(page)).toContainText(SAVED)
  expect(await names(page)).toEqual(["harbour", "alpha", "field-notes"])
  await expect(page.getByTestId("move-up")).toHaveCount(0)
  await noSidewaysOverflow(page)
  await touchTargets(page)
  expect(service.posts).toHaveLength(1)
  await button(page, "Save my order anyway").click()
  await expect(status(page)).toHaveText(SAVED)
  expect(await names(page)).toEqual(["field-notes", "alpha", "harbour"])
  expect(bodies()[1]).toEqual({ request_id: expect.any(String), order: bodies()[0]!.order, replaces: newer })
  expect(bodies()[1]!.request_id).not.toBe(bodies()[0]!.request_id)
})

test("on a conflict he can keep the newer order", async ({ app, page }) => {
  await app.open()
  await edit(page)
  await up(page, "alpha")
  service.saveElsewhere(["harbour", "alpha", "field-notes"])
  await button(page, "Save").click()
  await button(page, "Keep the newer order").click()
  expect(await names(page)).toEqual(["harbour", "alpha", "field-notes"])
  await expect(button(page, "Change order")).toBeVisible()
  expect(service.posts).toHaveLength(1)
})

test("Undo shows the former order after the read back", async ({ app, page }) => {
  service.saveElsewhere(["harbour", "alpha", "field-notes"])
  const seq = service.saveElsewhere(["alpha", "harbour", "field-notes"])
  await app.open()
  await expect(button(page, "Undo")).toBeVisible()
  expect(await names(page)).toEqual(["alpha", "harbour", "field-notes"])
  await button(page, "Undo").click()
  await expect.poll(() => names(page)).toEqual(["harbour", "alpha", "field-notes"])
  await expect(status(page)).toHaveText(SAVED)
  expect(bodies()).toEqual([{ request_id: expect.any(String), replaces: seq }])
  expect(service.posts[0]!.path).toBe("undo")
})

test("an Undo of an order that was changed meanwhile undoes nothing", async ({ app, page }) => {
  service.saveElsewhere(["harbour", "alpha", "field-notes"])
  await app.open()
  await expect(button(page, "Undo")).toBeVisible()
  service.saveElsewhere(["alpha", "field-notes", "harbour"])
  await button(page, "Undo").click()
  await expect(status(page)).toContainText("The order was changed meanwhile. Nothing was undone.")
  await expect.poll(() => names(page)).toEqual(["alpha", "field-notes", "harbour"])
})

test("another browser shows the new order after its next read", async ({ app, page, browser }) => {
  await app.open()
  const context = await browser.newContext()
  const other = await context.newPage()
  await other.route("**/*.json", (route) => {
    const content = app.files[new URL(route.request().url()).pathname.split("/").at(-1)!]
    return content === undefined ? route.fulfill({ status: 404 }) : route.fulfill({ contentType: "application/json", body: JSON.stringify(content) })
  })
  await service.attach(other)
  await other.goto(app.base)
  await expect(button(other, "Change order")).toBeVisible()
  await edit(page)
  await up(page, "alpha")
  await button(page, "Save").click()
  await expect(status(page)).toHaveText(SAVED)
  expect(await names(other)).toEqual(START)
  await other.evaluate(() => dispatchEvent(new Event("focus")))
  await expect.poll(() => names(other)).toEqual(["field-notes", "alpha", "harbour"])
  await context.close()
})

test("reads by time and by focus leave an open edit as it is", async ({ app, page }) => {
  await page.clock.install()
  await app.open()
  await edit(page)
  await up(page, "alpha")
  const reads = service.reads
  service.saveElsewhere(["harbour", "alpha", "field-notes"])
  await page.clock.fastForward(61_000)
  expect(service.reads).toBe(reads)
  await focus(page)
  await expect.poll(() => service.reads).toBe(reads + 1)
  expect(await names(page)).toEqual(["field-notes", "alpha", "harbour"])
  await button(page, "Cancel").click()
  await expect.poll(() => names(page)).toEqual(["harbour", "alpha", "field-notes"])
  // Outside the edit mode the page reads by itself again.
  service.saveElsewhere(["alpha", "harbour", "field-notes"])
  await page.clock.fastForward(61_000)
  await expect.poll(() => names(page)).toEqual(["alpha", "harbour", "field-notes"])
})

test("a login that may not write sees the order of the plan data, without edit and undo", async ({ app, page }) => {
  service.saveElsewhere(["harbour", "alpha", "field-notes"])
  service.saveElsewhere(["alpha", "harbour", "field-notes"])
  service.canWrite = false
  service.login = "visitor"
  await app.open()
  await expect(page.getByTestId("order-reason")).toHaveText("Only the owner can change the order.")
  // The service sends such a login no order, so the owner's stays unseen.
  expect(await names(page)).toEqual(START)
  await expect(button(page, "Change order")).toHaveCount(0)
  await expect(button(page, "Undo")).toHaveCount(0)
  await expect(page.getByText("your login")).toHaveCount(0)
})

for (const [state, status, reason] of [
  ["missing", 404, "Saving is not reachable now, so the order cannot be changed."],
  ["broken", 500, "The saved order could not be read, so it cannot be changed."],
  ["refused", 403, "This login may not read the saved order, so it cannot be changed."],
] as const) {
  test(`a ${state} state leaves the order of the plan data, without controls`, async ({ app, page }) => {
    service.down = status
    await app.open()
    await expect(page.getByTestId("order-reason")).toHaveText(reason)
    expect(await names(page)).toEqual(START)
    await expect(button(page, "Change order")).toHaveCount(0)
    await expect(button(page, "Undo")).toHaveCount(0)
    await noSidewaysOverflow(page)
    await touchTargets(page)
  })
}

test("after an unknown outcome a reply without the form of the service leaves it Not confirmed yet", async ({ app, page }) => {
  service.fail = ["unsent", "unsent", "unsent", "unsent"]
  await app.open()
  await edit(page)
  await up(page, "alpha")
  await button(page, "Save").click()
  await expect(button(page, "Save")).toBeEnabled({ timeout: 15_000 })
  service.down = 404
  await button(page, "Save").click()
  await expect(button(page, "Save")).toBeDisabled()
  await expect(button(page, "Save")).toBeEnabled({ timeout: 15_000 })
  await expect(status(page)).toHaveText("Not confirmed yet")
  service.down = null
  await button(page, "Save").click()
  await expect(status(page)).toHaveText(SAVED)
  expect(new Set(service.posts.map((p) => p.text)).size).toBe(1)
})

test("the newer order of a 409 is shown without another read", async ({ app, page }) => {
  await app.open()
  await edit(page)
  await up(page, "alpha")
  service.saveElsewhere(["harbour", "alpha", "field-notes"])
  service.unread = 500
  const reads = service.reads
  await button(page, "Save").click()
  await expect(status(page)).toContainText("A newer order is in force.")
  expect(await names(page)).toEqual(["harbour", "alpha", "field-notes"])
  expect(service.reads).toBe(reads)
})

test("an Undo without a confirmed outcome stays the same request after a read of another order", async ({ app, page }) => {
  service.saveElsewhere(["harbour", "alpha", "field-notes"])
  service.saveElsewhere(["alpha", "harbour", "field-notes"])
  service.fail = ["unsent", "unsent", "unsent", "unsent"]
  await app.open()
  await button(page, "Undo").click()
  await expect(button(page, "Undo")).toBeEnabled({ timeout: 15_000 })
  service.saveElsewhere(["field-notes", "harbour", "alpha"])
  await focus(page)
  await expect.poll(() => names(page)).toEqual(["field-notes", "harbour", "alpha"])
  await button(page, "Undo").click()
  await expect(status(page)).toContainText("Nothing was undone.")
  expect(service.posts).toHaveLength(5)
  expect(service.posts[4]!.text).toBe(service.posts[0]!.text)
})

test("a late confirmation does not replace a newer order", async ({ app, page }) => {
  service.fail = ["lost"]
  await app.open()
  await edit(page)
  await up(page, "alpha")
  await button(page, "Save").click()
  await expect.poll(() => service.posts.length).toBe(1)
  let release!: () => void
  service.gate = new Promise((done) => (release = done))
  service.saveElsewhere(["harbour", "alpha", "field-notes"])
  await focus(page)
  await expect.poll(() => service.posts.length).toBe(2)
  service.unread = 500
  release()
  await expect(page.getByTestId("move-up")).toHaveCount(0)
  await expect.poll(() => names(page)).toEqual(["harbour", "alpha", "field-notes"])
})

test("while saving is not possible the draft stays; where the right to write ends it is hidden until it is back", async ({ app, page }) => {
  await page.clock.install()
  await app.open()
  await edit(page)
  await up(page, "alpha")
  const drafted = ["field-notes", "alpha", "harbour"]
  service.unread = 500
  await focus(page)
  await expect(button(page, "Save")).toBeDisabled()
  await expect(page.getByTestId("order-reason")).toHaveText("The saved order could not be read, so it cannot be changed.")
  await expect(button(page, "Cancel")).toBeEnabled()
  expect(await names(page)).toEqual(drafted)
  service.unread = null
  service.canWrite = false
  await focus(page)
  await expect(page.getByTestId("order-reason")).toHaveText("Only the owner can change the order.")
  await expect(button(page, "Save")).toHaveCount(0)
  await expect(button(page, "Cancel")).toHaveCount(0)
  expect(await names(page)).toEqual(START)
  await noSidewaysOverflow(page)
  await touchTargets(page)
  // The page finds by itself that the owner is back.
  service.canWrite = true
  await page.clock.fastForward(61_000)
  await expect(button(page, "Save")).toBeEnabled()
  expect(await names(page)).toEqual(drafted)
  await button(page, "Save").click()
  await expect(status(page)).toHaveText(SAVED)
})

test("Cancel works while saving is not possible", async ({ app, page }) => {
  await app.open()
  await edit(page)
  await up(page, "alpha")
  service.unread = 500
  await focus(page)
  await expect(button(page, "Save")).toBeDisabled()
  await button(page, "Cancel").click()
  expect(await names(page)).toEqual(START)
  await expect(page.getByTestId("move-up")).toHaveCount(0)
})

test("the last order that was read stays after a failed read", async ({ app, page }) => {
  service.saveElsewhere(["harbour", "alpha", "field-notes"])
  await app.open()
  await expect.poll(() => names(page)).toEqual(["harbour", "alpha", "field-notes"])
  service.unread = 500
  await focus(page)
  await expect(page.getByTestId("order-reason")).toHaveText("The saved order could not be read, so it cannot be changed.")
  expect(await names(page)).toEqual(["harbour", "alpha", "field-notes"])
  await expect(button(page, "Change order")).toHaveCount(0)
})

test("an Undo without a confirmed outcome is the same request after a reload", async ({ app, page }) => {
  service.saveElsewhere(["harbour", "alpha", "field-notes"])
  service.saveElsewhere(["alpha", "harbour", "field-notes"])
  service.fail = ["unsent", "unsent", "unsent", "unsent"]
  await app.open()
  await button(page, "Undo").click()
  await expect(button(page, "Undo")).toBeEnabled({ timeout: 15_000 })
  await page.reload()
  await button(page, "Undo").click()
  await expect.poll(() => names(page)).toEqual(["harbour", "alpha", "field-notes"])
  expect(service.posts).toHaveLength(5)
  expect(service.posts[4]!.text).toBe(service.posts[0]!.text)
  // Its outcome is known now, so the next one is new.
  await expect(button(page, "Undo")).toBeEnabled()
  await page.reload()
  await button(page, "Undo").click()
  await expect.poll(() => service.posts.length).toBe(6)
  expect(service.posts[5]!.body.request_id).not.toBe(service.posts[0]!.body.request_id)
})
