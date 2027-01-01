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
  await expect(page.getByRole("heading", { name: "Projects", exact: true, level: 1 })).toBeVisible()

  await page.keyboard.press("/")
  await expect(page.getByRole("combobox", { name: "Search items" })).toBeFocused()
  await page.keyboard.press("Escape")

  await page.getByRole("link", { name: "Now" }).filter({ visible: true }).click()
  await expect(page).toHaveURL(/#\/now$/)
  await expect(page.getByRole("heading", { name: "Now", exact: true, level: 1 })).toBeVisible()
  await page.goBack()
  await expect(page.getByRole("heading", { name: "Projects", exact: true, level: 1 })).toBeVisible()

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
  await expect(page.getByRole("heading", { name: "Now", exact: true, level: 1 })).toBeVisible()
  await page.goBack()
  await expect(page).toHaveURL("about:blank")
})

test("WEB-SERVE-FOLDER: an old address, a step further and Back ends at the new address", async ({ app, page }) => {
  app.files = { "plan.json": plan(harbourItems()), "groups.json": harbourGroups }
  await app.open("#fpr=harbour")
  await expect(page.getByTestId("path")).toHaveText("Projects›harbour")
  await page.getByRole("link", { name: "Now", exact: true }).filter({ visible: true }).click()
  await expect(page.getByRole("heading", { name: "Now", exact: true, level: 1 })).toBeVisible()
  await page.goBack()
  await expect(page).toHaveURL(`${app.base}#/project/harbour`)
  await expect(page.getByTestId("path")).toHaveText("Projects›harbour")
})

test("data older than 15 minutes is marked", async ({ app, page }) => {
  app.files["plan.json"] = plan(undefined, { keeper_read_at: new Date(Date.now() - 16 * 60_000).toISOString() })
  await app.open()
  await expect(page.getByTestId("data-age")).toHaveAttribute("data-stale", "true")
  await expect(page.getByTestId("data-age")).toContainText("16 min old")
})

test("an unchanged plan stays fresh until the Keeper read is older than 15 minutes", async ({ app, page }) => {
  const generated = new Date(Date.now() - 2 * 3600_000).toISOString()
  app.files["plan.json"] = plan(undefined, { generated })
  await app.open()
  await expect(page.getByTestId("data-age")).toHaveAttribute("data-stale", "false")
  await expect(page.getByTestId("build-stamp")).toHaveAttribute("title", `Plan last changed ${generated}`)
  app.files["plan.json"] = plan(undefined, { generated, keeper_read_at: new Date(Date.now() - 16 * 60_000).toISOString() })
  await page.reload()
  await expect(page.getByTestId("data-age")).toHaveAttribute("data-stale", "true")
  await expect(page.getByTestId("data-age")).toContainText("16 min old")
})

test("the header and page navigation keep the space used before Telemetry and the read stamp", async ({ app, page }, info) => {
  const width = { desktop: 1400, laptop: 1024, phone: 390 }[info.project.name]!
  await page.setViewportSize({ width, height: page.viewportSize()!.height })
  await app.open()
  await expect(page.getByTestId("build-stamp")).toBeVisible()
  const header = page.locator("body header").first()
  const navigation = page.getByRole("navigation", { name: "Pages", exact: true })
  expect((await header.boundingBox())?.height).toBe(57)
  expect((await navigation.boundingBox())?.height).toBe(width === 390 ? 57 : 40)
  expect(await header.getByRole("navigation", { name: "Pages", exact: true }).count()).toBe(width === 390 ? 0 : 1)
  await expect(navigation.getByRole("link", { name: "Decisions", exact: true })).toHaveAttribute("title", "Decisions")
  await noSidewaysOverflow(page)
  if (width === 1024) {
    // The graph gesture tests shrink the laptop viewport by 60 px during a layout.
    await page.setViewportSize({ width: width - 60, height: page.viewportSize()!.height })
    await expect(header.getByRole("navigation", { name: "Pages", exact: true })).toBeVisible()
    expect((await header.boundingBox())?.height).toBe(57)
    expect((await navigation.boundingBox())?.height).toBe(40)
  }
})

test("with only a snapshot time the Keeper stamp says last check unknown", async ({ app, page }) => {
  const generated = new Date(Date.now() - 2 * 3600_000).toISOString()
  app.files["plan.json"] = plan(undefined, { generated, keeper_read_at: null })
  await app.open()
  await expect(page.getByTestId("data-age")).toHaveText("Last check unknown")
  await expect(page.getByTestId("data-age")).toHaveAttribute("data-stale", "false")
})

test("UI-FLOW-TESTS: a missing or broken plan gives a plain sentence", async ({ app, page }) => {
  app.files = {}
  await app.open()
  await expect(page.getByText("No data about the plan yet.")).toBeVisible()
  app.files = { "plan.json": "{" }
  await page.reload()
  await expect(page.getByText("plan.json could not be read.")).toBeVisible()
})

test("each page has one visible title", async ({ app, page }) => {
  const { width, height } = page.viewportSize()!
  if (width === 1440) await page.setViewportSize({ width: 1400, height })
  const decision = { id: "D-1", text: "Build the pier", attribute: "human" }
  app.files = { "plan.json": plan(harbourItems(), { decisions: [decision] }), "groups.json": harbourGroups }
  for (const [address, title] of [
    ["#/", "Projects"], ["#/questions", "Questions"], ["#/decisions", "Decisions"],
    ["#/questions/history", "Questions"], ["#/decisions/D-1", "Decisions"],
    ["#/now", "Now"], ["#/pulls", "Pull requests"], ["#/telemetry", "Telemetry"],
    ["#/settings", "Settings"], ["#/project/harbour", "harbour"],
    ["#/project/harbour?item=SCREEN-1", "SCREEN-1"],
  ]) {
    await app.open(address)
    await expect(page.locator("h1")).toHaveCount(1)
    await expect(page.locator("h1")).toHaveText(title!)
    await expect(page.locator("h1")).toBeVisible()
    if (!address!.startsWith("#/project/")) {
      await expect(page.getByTestId("path")).toHaveCount(0)
      await expect(page.locator("main").getByText(title!, { exact: true })).toHaveCount(1)
    }
    await noSidewaysOverflow(page)
  }
})

test("long current breadcrumbs fit and can show their full text", async ({ app, page }, info) => {
  const name = "LONG-BREADCRUMB-".repeat(12) + "END"
  app.files = { "plan.json": plan(harbourItems()), "groups.json": harbourGroups }
  await app.open(`#/decisions/${name}`)
  await expect(page.getByText(`Decision ${name} is not in this plan.`, { exact: true })).toBeVisible()
  await noSidewaysOverflow(page)
  for (const address of [`#/questions/harbour%3A${name}`, `#/project/harbour?item=${name}`]) {
    await app.open(address)
    const path = page.getByRole("navigation", { name: "Path", exact: true })
    const current = path.locator('[aria-current="location"]')
    const label = current.getByText(name, { exact: true })
    await expect(label).toBeVisible()
    await expect.poll(() => label.evaluate((element) => ({
      ellipsis: getComputedStyle(element).textOverflow,
      clipped: element.scrollWidth > element.clientWidth && element.clientWidth > 0,
      inside: element.getBoundingClientRect().right <= element.closest("nav")!.getBoundingClientRect().right,
    }))).toEqual({ ellipsis: "ellipsis", clipped: true, inside: true })
    const trigger = current.getByRole("button", { name })
    if (info.project.name === "phone") await trigger.tap()
    else {
      await trigger.focus()
      await page.keyboard.press("Enter")
    }
    const disclosed = page.locator("[popover]:popover-open")
    await expect(disclosed.getByText(name, { exact: true })).toBeVisible()
    await expect.poll(() => disclosed.evaluate((element) => element.scrollWidth <= element.clientWidth)).toBe(true)
    await page.keyboard.press("Escape")
    await expect(disclosed).toHaveCount(0)
    await noSidewaysOverflow(page)
  }
})
