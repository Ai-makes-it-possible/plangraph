import { item, plan, pullRow, pullsFile } from "./support/fixtures.ts"
import { expect, noSidewaysOverflow, test, touchTargets } from "./support/test.ts"

const ago = (s: number) => new Date(Date.now() - s * 1000).toISOString()

const items = [item("alpha", "BUILD-1", "in_review", "BUILD", [], { title: "Build the frame" })]

const rows = () => [
  pullRow(11, { items: ["alpha:BUILD-1", "alpha:GONE"], opened_at: ago(3 * 86400), waits_for: "in_queue", detail: "1", queue_position: 1 }),
  pullRow(12, { title: `A very long title ${"word-".repeat(60)}`, opened_at: ago(7200), waits_for: "check_failed", detail: "unit tests" }),
  pullRow(13, { title: "No address", url: null, opened_at: null }),
]
const pulls = (over: Record<string, unknown> = {}) => pullsFile(rows(), over)

test("WEB-NEXT-PULL-REQUESTS: rows by reason with links, items and age", async ({ app, page }) => {
  app.files = { "plan.json": plan(items), "pull-requests.json": pulls() }
  await app.open("#/pulls")
  const rows = page.getByTestId("pull-row")
  await expect(rows).toHaveCount(3)
  await expect(rows.nth(0)).toContainText("A check failed: unit tests")
  await expect(rows.nth(0)).toContainText("2 h 0 min")
  await expect(rows.nth(1)).toContainText("Draft")
  await expect(rows.nth(1).getByRole("link")).toHaveCount(0)
  await expect(rows.nth(2).getByText("Waits in the queue at place 1", { exact: true })).toBeVisible()
  await expect(rows.nth(2)).toContainText("3 days")
  await expect(rows.nth(2)).toContainText("alpha:GONE")
  await expect(rows.nth(2).getByRole("link", { name: /#11 Add the frame/ })).toHaveAttribute("href", "https://github.com/owner/plan/pull/11")
  await expect(page.locator("main")).toContainText("List as of 1 min ago")
  await expect(page.locator("main")).not.toContainText("could not be updated")
  await noSidewaysOverflow(page)
  await touchTargets(page)

  await rows.nth(2).getByRole("link", { name: /BUILD-1/ }).click()
  await expect(page).toHaveURL(/#\/project\/alpha\?.*item=BUILD-1$/)
  await expect(page.getByTestId("details").getByRole("heading", { level: 3 })).toHaveText("Build the frame")
})

test("WEB-NEXT-PULL-REQUESTS: what the file warns of is said", async ({ app, page }) => {
  const warnings = [
    { code: "unreadable_run_records", count: 2 },
    { code: "incomplete_items", number: 11 },
    { code: "incomplete_items", number: 13 },
    { code: "something_new" },
  ]
  app.files = { "plan.json": plan(items), "pull-requests.json": pulls({ warnings }) }
  await app.open("#/pulls")
  const rows = page.getByTestId("pull-row")
  const missing = "Not all items could be read."
  await expect(rows.filter({ hasText: "#11" })).toContainText(missing)
  await expect(rows.filter({ hasText: "#13" })).toContainText(missing)
  await expect(rows.filter({ hasText: "#12" })).not.toContainText(missing)
  const above = page.getByTestId("pull-warning")
  await expect(above).toHaveText(["2 run records could not be read, so a review may be missing below.", "something new"])
  await noSidewaysOverflow(page)
})

test("WEB-NEXT-PULL-REQUESTS: a failed update says from when the list is", async ({ app, page }) => {
  app.files = { "plan.json": plan(items), "pull-requests.json": pulls({ error: "boom", last_good_at: "2030-01-05T06:07:00Z" }) }
  await app.open("#/pulls")
  await expect(page.locator("main")).toContainText("The list could not be updated: it is from 2030-01-05 06:07 UTC")
  await expect(page.locator("main")).not.toContainText("boom")
  await expect(page.getByTestId("pull-row")).toHaveCount(3)
})

test("WEB-NEXT-PULL-REQUESTS: a missing, broken or empty file is a sentence", async ({ app, page }) => {
  app.files = { "plan.json": plan(items) }
  await app.open("#/pulls")
  await expect(page.locator("main")).toContainText("No data about pull requests yet.")

  app.files["pull-requests.json"] = "{"
  await page.reload()
  await expect(page.locator("main")).toContainText("pull-requests.json could not be read.")

  app.files["pull-requests.json"] = pulls({ pull_requests: [] })
  await page.reload()
  await expect(page.locator("main")).toContainText("No open pull request.")
})
