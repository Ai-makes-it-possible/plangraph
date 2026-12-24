import { harbourGroups, harbourItems, item, plan } from "./support/fixtures.ts"
import { painted } from "./support/painted.ts"
import { expect, noSidewaysOverflow, test, touchTargets } from "./support/test.ts"

const sha = "0123456789abcdef0123456789abcdef01234567"

function files() {
  const items = harbourItems()
  const screen = items.find((i) => i.key === "harbour:SCREEN-1")!
  Object.assign(screen, {
    title: "Draw the first screen",
    description: `The screen shows the store.\n\nA long word ${"x".repeat(300)} must wrap.`,
    done_criteria: "The screen is drawn at three sizes.",
    role: "writer",
    claimed_by: "worker-one",
    evidence: [
      { kind: "commit", at: "2030-01-03T08:30:00Z", verified: true, ref: { sha, repo: "someone/harbour" } },
      { kind: "note", ref: { nested: { deeper: true } } },
      { kind: "review", ref: { prs: [{ pr: 7 }] } },
    ],
    reviews: [{ reviewer: "reader-two", family: "other" }],
  })
  items.push(item("harbour", "OLD-1", "cancelled", null, [], { title: "A dropped idea" }))
  return { "plan.json": plan(items), "groups.json": harbourGroups }
}

const at = "#/project/harbour?open=interface&phase=SCREENS&item=SCREEN-1"

test("WEB-NEXT-DETAILS: an item address shows its facts, links and reviews", async ({ app, page }) => {
  app.files = files()
  await app.open(at)
  const details = page.getByTestId("details")
  await expect(details.getByRole("heading", { level: 3 })).toHaveText("Draw the first screen")
  await expect(details).toContainText("harbour:SCREEN-1")
  await expect(details.getByTestId("state")).toHaveText("Open")
  await expect(details.getByTestId("waits")).toContainText("INDEX-1")
  await expect(details.getByTestId("waits")).not.toContainText("STORE-1")
  await expect(details.getByTestId("waits")).toContainText("The owner: a question or a task only the owner can do.")
  await expect(details.getByTestId("depends-on").getByRole("link")).toHaveCount(2)
  await expect(details.getByTestId("depends-on")).toContainText("Done")
  await expect(details.getByTestId("needed-by").getByRole("link")).toHaveCount(2)
  await expect(details).toContainText("The screen is drawn at three sizes.")
  await expect(details).toContainText("worker-one")
  await expect(details).toContainText("2030-01-01 10:00")
  await expect(details.getByRole("link", { name: "commit 0123456" })).toHaveAttribute("href", `https://github.com/someone/harbour/commit/${sha}`)
  await expect(details.getByTestId("evidence")).toContainText("pull request #7")
  await expect(details.getByTestId("evidence").getByRole("link")).toHaveCount(1)
  await expect(details).toContainText("reader-two")
  await expect(details).not.toContainText("[object")
  await expect(details).not.toContainText("deeper")
  // Beside the panel the graph is drawn too; the page is measured once it is there.
  if (page.viewportSize()!.width >= 640) await painted(page)
  await noSidewaysOverflow(page)
  expect(await details.evaluate((el) => el.scrollWidth - el.clientWidth)).toBe(0)
  await touchTargets(page)

  await details.getByTestId("needed-by").getByRole("link", { name: /PHONE-1/ }).click()
  await expect(page).toHaveURL(/phase=PHONE&item=PHONE-1$/)
  await expect(details.getByTestId("state")).toHaveText("In review")
  await page.goBack()
  await expect(details.getByRole("heading", { level: 3 })).toHaveText("Draw the first screen")
})

test("WEB-NEXT-DETAILS: the old address form opens the item, over projects and without a phase box", async ({ app, page }) => {
  app.files = files()
  await app.open("#sel=harbour%3ASCREEN-1")
  await expect(page).toHaveURL(/#\/project\/harbour\?open=interface&phase=SCREENS&item=SCREEN-1$/)
  await expect(page.getByTestId("details")).toContainText("Draw the first screen")

  await app.open("#sel=field-notes:NOTE-1")
  await expect(page).toHaveURL(/#\/project\/field-notes\?.*item=NOTE-1$/)
  await expect(page.getByTestId("details")).toContainText("harbour · STORE-1")

  await app.open("#sel=harbour:OLD-1")
  await expect(page.getByTestId("details")).toContainText("A dropped idea")
  await expect(page.getByTestId("details").getByTestId("state")).toHaveText("Cancelled")

  await app.open("#sel=harbour:NOWHERE")
  await expect(page.locator("main")).toContainText("There is no item harbour:NOWHERE in the plan.")
})

test("WEB-NEXT-DETAILS: Back to the list and Escape step out one level at a time", async ({ app, page }) => {
  app.files = files()
  await app.open(at)
  const panel = page.getByTestId("panel")
  await panel.getByRole("button", { name: "All items of the phase" }).click()
  await expect(page).toHaveURL(/phase=SCREENS$/)
  await expect(panel.locator('[data-testid="item-row"][aria-current="true"]')).toContainText("SCREEN-1")
  await panel.locator('[data-key="harbour:SCREEN-2"]').click()
  await expect(panel.getByTestId("details")).toContainText("screen 2 task")
  await page.keyboard.press("Escape")
  await expect(panel.getByTestId("item-row")).toHaveCount(2)
  await page.keyboard.press("Escape")
  await expect(panel).toHaveCount(0)
})

test("WEB-NEXT-DETAILS: an unknown item of an open phase is named", async ({ app, page }) => {
  app.files = files()
  await app.open("#/project/harbour?phase=SCREENS&item=NOPE")
  await expect(page.getByTestId("details")).toContainText("There is no item harbour:NOPE in the plan.")
})

test("WEB-NEXT-DETAILS: a cancelled dependency stands as cancelled and is not waited for", async ({ app, page }) => {
  app.files = files()
  app.files["plan.json"] = plan([...harbourItems(), item("harbour", "OFF-1", "cancelled", "CACHE"), item("harbour", "FREE-1", "open", "CACHE", ["OFF-1"])])
  await app.open("#/project/harbour?open=data&phase=CACHE&item=FREE-1")
  const details = page.getByTestId("details")
  await expect(details.getByTestId("waits")).toContainText("Nothing: it can start.")
  await expect(details.getByTestId("waits")).not.toContainText("OFF-1")
  await expect(details.getByTestId("depends-on").getByRole("link", { name: /OFF-1/ })).toContainText("Cancelled")
})
