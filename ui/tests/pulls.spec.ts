import { item, plan } from "./support/fixtures.ts"
import { expect, noSidewaysOverflow, test, touchTargets } from "./support/test.ts"

const ago = (s: number) => new Date(Date.now() - s * 1000).toISOString()

const items = [item("alpha", "BUILD-1", "in_review", "BUILD", [], { title: "Build the frame" })]

const pulls = (over: Record<string, unknown> = {}) => ({
  schema: 1,
  generated_at: ago(90),
  repository: "owner/plan",
  last_good_at: ago(90),
  error: null,
  pull_requests: [
    { number: 11, title: "Add the frame", url: "https://github.com/owner/plan/pull/11", items: ["alpha:BUILD-1", "alpha:GONE"], opened_at: ago(3 * 86400), waits_for: "in_queue", queue_position: 1 },
    { number: 12, title: `A very long title ${"word-".repeat(60)}`, url: "https://github.com/owner/plan/pull/12", items: [], opened_at: ago(7200), waits_for: "check_failed", detail: "unit tests" },
    { number: 13, title: "No address", url: null, items: [], opened_at: null, waits_for: "draft" },
  ],
  ...over,
})

test("WEB-NEXT-PULL-REQUESTS: rows by reason with links, items and age", async ({ app, page }) => {
  app.files = { "plan.json": plan(items), "pull-requests.json": pulls() }
  await app.open("#/pulls")
  const rows = page.getByTestId("pull-row")
  await expect(rows).toHaveCount(3)
  await expect(rows.nth(0)).toContainText("A check failed: unit tests")
  await expect(rows.nth(0)).toContainText("2 h 0 min")
  await expect(rows.nth(1)).toContainText("Draft")
  await expect(rows.nth(1).getByRole("link")).toHaveCount(0)
  await expect(rows.nth(2)).toContainText("Waits in the queue at place 1")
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
  await expect(page.locator("main")).toContainText("The pull request file could not be read.")

  app.files["pull-requests.json"] = pulls({ pull_requests: [] })
  await page.reload()
  await expect(page.locator("main")).toContainText("No open pull request.")
})
