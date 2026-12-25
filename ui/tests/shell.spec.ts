import { execFileSync } from "node:child_process"
import { harbourGroups, harbourItems, plan } from "./support/fixtures.ts"
import { expect, noSidewaysOverflow, test, touchTargets } from "./support/test.ts"

test("UI-FLOW-TESTS: frame with page names, search, path, build stamp and data age", async ({ app, page }) => {
  await app.open()
  for (const name of ["Projects", "Now", "Pull requests"]) {
    await expect(page.getByRole("link", { name, exact: true }).filter({ visible: true }).first()).toBeVisible()
  }
  // The page under test is the one of this commit, not an older build.
  await expect(page.getByTestId("build-stamp")).toContainText(`build ${execFileSync("git", ["rev-parse", "--short", "HEAD"]).toString().trim()}`)
  await expect(page.getByTestId("data-age")).toHaveAttribute("data-stale", "false")
  await expect(page.getByTestId("path")).toHaveText("Projects")

  await page.keyboard.press("/")
  await expect(page.getByRole("combobox", { name: "Search items" })).toBeFocused()
  await page.keyboard.press("Escape")

  await page.getByRole("link", { name: "Now" }).filter({ visible: true }).click()
  await expect(page).toHaveURL(/#\/now$/)
  await expect(page.getByTestId("path")).toHaveText("Now")
  await page.goBack()
  await expect(page.getByTestId("path")).toHaveText("Projects")

  await expect(page.getByTestId("project-row").first()).toBeVisible()
  await noSidewaysOverflow(page)
  await touchTargets(page)
})

const opened = /#\/project\/harbour\?open=interface&phase=SCREENS&item=SCREEN-1$/

test("WEB-SERVE-FOLDER: an old #sel= or ?sel= link opens the item and takes its new form", async ({ app, page }) => {
  app.files = { "plan.json": plan(harbourItems()), "groups.json": harbourGroups }
  for (const old of ["#sel=harbour%3ASCREEN-1", "?sel=harbour%3ASCREEN-1"]) {
    await page.goto("about:blank")
    await app.open(old)
    await expect(page).toHaveURL(opened)
    expect(new URL(page.url()).search).toBe("")
    await expect(page.getByTestId("details")).toContainText("harbour:SCREEN-1")
    // The old address left no entry of its own, so one step back leaves the page.
    await page.goBack()
    await expect(page).toHaveURL("about:blank")
  }
})

test("WEB-SERVE-FOLDER: an address of an old tab opens its page without a history entry", async ({ app, page }) => {
  await app.open("#gc=3&pg=hosts")
  await expect(page).toHaveURL(`${app.base}#/now`)
  await expect(page.getByTestId("path")).toHaveText("Now")
  await page.goBack()
  await expect(page).toHaveURL("about:blank")
})

test("WEB-SERVE-FOLDER: an old address, a step further and Back ends at the new address", async ({ app, page }) => {
  app.files = { "plan.json": plan(harbourItems()), "groups.json": harbourGroups }
  await app.open("#fpr=harbour")
  await expect(page.getByTestId("path")).toHaveText("Projects›harbour")
  await page.getByRole("link", { name: "Now", exact: true }).filter({ visible: true }).click()
  await expect(page.getByTestId("path")).toHaveText("Now")
  await page.goBack()
  await expect(page).toHaveURL(`${app.base}#/project/harbour`)
  await expect(page.getByTestId("path")).toHaveText("Projects›harbour")
})

test("data older than 15 minutes is marked", async ({ app, page }) => {
  app.files["plan.json"] = plan(undefined, { generated: new Date(Date.now() - 16 * 60_000).toISOString() })
  await app.open()
  await expect(page.getByTestId("data-age")).toHaveAttribute("data-stale", "true")
  await expect(page.getByTestId("data-age")).toContainText("16 min old")
})

test("UI-FLOW-TESTS: a missing or broken plan gives a plain sentence", async ({ app, page }) => {
  app.files = {}
  await app.open()
  await expect(page.getByText("No data about the plan yet.")).toBeVisible()
  app.files = { "plan.json": "{" }
  await page.reload()
  await expect(page.getByText("plan.json could not be read.")).toBeVisible()
})
