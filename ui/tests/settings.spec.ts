import { stamp } from "./support/fixtures.ts"
import { chooseSettingsArea, expect, noSidewaysOverflow, test, touchTargets } from "./support/test.ts"

const row = (id: string, over: Record<string, unknown> = {}) => ({
  id,
  subject: "Places and limits",
  name: `Writers on ${id}`,
  value: "3",
  default: null,
  hidden: false,
  file: "deploy/feeder/policy.toml",
  line: 41,
  hosts: id,
  projects: "all",
  in_force: "yes",
  running: "3",
  reason: null,
  answered_at: stamp(60),
  ...over,
})

const settings = () => ({
  schema: 1,
  generated_at: stamp(90),
  faults: ["hosts.json: could not be read"],
  settings: [
    row("alpha"),
    row("beta", { in_force: "no", running: "2" }),
    row("gamma", { in_force: "unknown", running: null, reason: "the timer is not active", answered_at: stamp(7200) }),
    row("delta", { value: "hidden", running: "hidden", hidden: true, name: `A very long name ${"word-".repeat(50)}` }),
    row("route", { subject: "Routes", name: "Models of route auto", value: `vendor/${"long-model-".repeat(20)}` }),
  ],
})

test("WEB-NEXT-SETTINGS: settings by subject with source, scope and whether they are in force", async ({ app, page }) => {
  app.files["settings.json"] = settings()
  await app.open()
  await page.getByRole("link", { name: "Settings", exact: true }).filter({ visible: true }).click()
  await expect(page).toHaveURL(/#\/settings$/)
  await expect(page.getByRole("heading", { level: 1, name: "Settings", exact: true })).toBeVisible()
  const rows = page.getByTestId("setting")
  const beta = rows.filter({ hasText: "Writers on beta" })
  await expect(beta.locator("summary")).toBeVisible()
  expect((await beta.boundingBox())!.height).toBeLessThanOrEqual(44)
  await beta.locator("summary").click()
  await expect(beta).toContainText("Differs: the service runs with 2")
  await expect(beta).toContainText("deploy/feeder/policy.toml line 41")
  await expect(beta).toContainText("Computers: beta")
  await expect(beta).toContainText("Projects: all")
  await expect(rows.first()).toContainText("Writers on beta")
  await expect(page.locator("main")).toContainText("hosts.json: could not be read")
  await chooseSettingsArea(page, "Places and limits")
  const gamma = rows.filter({ hasText: "Writers on gamma" })
  await gamma.locator("summary").click()
  await expect(gamma).toContainText("Unknown: the timer is not active. Last answer 2 h 0 min ago.")
  await expect(rows.filter({ hasText: "Models of route auto" })).toBeHidden()
  await chooseSettingsArea(page, "Routes")
  await page.reload()
  await expect(page).toHaveURL(/area=Routes/)
  await expect(rows.filter({ hasText: "Models of route auto" })).toBeVisible()
  await noSidewaysOverflow(page)
  await touchTargets(page)

  const search = page.getByRole("searchbox", { name: "Search settings" })
  if (page.viewportSize()!.width < 640) {
    const title = page.getByRole("heading", { level: 1, name: "Settings" })
    const [inputBox, titleBox] = await Promise.all([search.boundingBox(), title.boundingBox()])
    expect(inputBox!.x).toBe(titleBox!.x)
    expect(inputBox!.width).toBe(titleBox!.width)
  }
  await search.fill("writers on beta")
  await expect(page.getByRole("heading", { name: "Places and limits", exact: true })).toBeVisible()
  await search.fill("route auto")
  await expect(rows.filter({ visible: true })).toHaveCount(1)
  await expect(rows.filter({ visible: true })).toBeVisible()
  await search.fill("nothing at all")
  await expect(page.locator("main")).toContainText("No setting matches.")
  await search.fill("")
  await chooseSettingsArea(page, "Differs")
  await expect(rows.filter({ visible: true })).toHaveCount(1)
  await expect(rows.filter({ visible: true })).toContainText("Writers on beta")
  await noSidewaysOverflow(page)
  await touchTargets(page)
})

test("WEB-NEXT-SETTINGS: without the file the page says so", async ({ app, page }) => {
  await app.open("#/settings")
  await expect(page.getByRole("heading", { level: 1, name: "Settings" })).toBeAttached()
  await expect(page.locator("main")).toContainText("No data about settings yet.")
})

test("a matching registry limit says what the computer read", async ({ app, page }) => {
  app.files["settings.json"] = {
    settings: [row("hosts.json#hosts.sample.caps.max_runs", {
      name: "Runs at once on sample", file: "hosts.json", registry: true, seen_on: "sample",
    })],
  }
  await app.open("#/settings?area=Places+and+limits")
  const setting = page.getByTestId("setting")
  await expect(setting.getByRole("img", { name: "Read by this computer" })).toBeVisible()
  await setting.locator("summary").click()
  await expect(setting.getByText("Read by this computer (sample)", { exact: true })).toBeVisible()
  await expect(setting.getByText("Read by this computer: 3", { exact: true })).toBeVisible()
})

test("Differs opens groups of settings with the same name", async ({ app, page }) => {
  app.files["settings.json"] = { ...settings(), settings: [
    row("x.toml#first", { name: "Writers", in_force: "no", value: "3", running: "2" }),
    row("x.toml#second", { name: "Writers", in_force: "no", value: "5", running: "4" }),
  ] }
  await app.open("#/settings")
  await expect(page.getByText("Writers (2)", { exact: true })).toBeVisible()
  const rows = page.getByTestId("setting").filter({ visible: true })
  await expect(rows).toHaveCount(2)
  await expect(rows.nth(0).locator("summary")).toContainText("3")
  await expect(rows.nth(1).locator("summary")).toContainText("5")
})

test("WEB-NEXT-SETTINGS: opening the page again reads the file again", async ({ app, page }) => {
  await app.open("#/settings")
  await expect(page.locator("main")).toContainText("No data about settings yet.")
  // The next publication puts the file there.
  app.files["settings.json"] = settings()
  const nav = (name: string) => page.getByRole("link", { name, exact: true }).filter({ visible: true }).click()
  await nav("Now")
  await nav("Settings")
  await chooseSettingsArea(page, "Places and limits")
  await expect(page.getByTestId("setting").filter({ hasText: "Writers on alpha" })).toBeVisible()
})

test("a settings edit waits for the running value and can be undone", async ({ app, page }) => {
  if (page.viewportSize()?.width === 1440) await page.setViewportSize({ width: 1400, height: 900 })
  const key = "deploy/feeder/policy.toml#batch_max_items"
  const at = stamp(60)
  let wish: { seq: number; value: number | null; at: string } | undefined
  await page.route("**/next/api/state", (route) => route.fulfill({ json: {
    login: "alex", can_write: true, login_header: true, answers: {},
    order: { order: [], seq: 0 },
    editable_settings: { [key]: { min: 1, max: 20 } },
    settings: wish ? { [key]: wish } : {},
  } }))
  await page.route("**/next/api/setting", async (route) => {
    const request = route.request().postDataJSON()
    expect(request.key).toBe(key)
    expect(await route.request().headerValue("plangraph-login")).toBe("alex")
    expect(request.replaces).toBe(wish?.seq ?? 0)
    expect(request.before).toBe(wish ? 4 : 3)
    expect(request.value).toBe(wish ? null : 4)
    wish = { seq: (wish?.seq ?? 0) + 1, at, value: request.value }
    await route.fulfill({ json: { saved: true, ...wish, login: "alex" } })
  })
  const source = row(key, { name: "Items for one writer", value: "3", running: "3", answered_at: at })
  app.files["settings.json"] = { settings: [source, row("read-only")] }
  await app.open("#/settings")
  const editable = page.getByTestId("setting").filter({ hasText: "Items for one writer" })
  const readOnly = page.getByTestId("setting").filter({ hasText: "Writers on read-only" })
  await expect(readOnly.getByRole("button")).toHaveCount(0)
  await editable.locator("summary").click()
  await editable.getByRole("spinbutton").fill("4")
  await editable.getByRole("button", { name: "Save edit" }).click()
  await expect(editable.getByRole("status")).toHaveText("Saved")
  const changes = { [key]: { seq: 1, state: "waiting", target: 4, link: "https://forge.example.invalid/owner/repo/pull/34" } }
  app.files["settings.json"] = { settings: [{ ...source, value: "4" }], changes }
  await page.evaluate(() => window.dispatchEvent(new Event("focus")))
  await expect(editable.getByRole("status")).toContainText("Waiting")
  await expect(editable.getByRole("link", { name: "Pull request" })).toHaveAttribute("href", changes[key].link)
  app.files["settings.json"] = { settings: [{ ...source, value: "4", running: "4", answered_at: stamp(30) }], changes }
  await page.evaluate(() => window.dispatchEvent(new Event("focus")))
  await expect(editable.getByRole("status")).toContainText("In force")
  await noSidewaysOverflow(page)
  await touchTargets(page)
  await editable.getByRole("button", { name: "Undo edit" }).click()
  await expect.poll(() => wish?.value).toBeNull()
})

test("a failed refresh and filters preserve the pending settings request", async ({ app, page }) => {
  const key = "deploy/feeder/policy.toml#batch_max_items"
  const requests: unknown[] = []
  let settingsUnreadable = false
  let confirming = false
  await page.route("**/next/api/state", (route) => route.fulfill({ json: {
    login: "alex", can_write: true, login_header: true, answers: {},
    order: { order: [], seq: 0 },
    ...settingsUnreadable
      ? { settings_unreadable: true }
      : { editable_settings: { [key]: { min: 1, max: 20 } }, settings: {} },
  } }))
  await page.route("**/next/api/setting", async (route) => {
    requests.push(route.request().postDataJSON())
    if (!confirming) await route.abort()
    else await route.fulfill({ json: { saved: true, seq: 1, at: stamp(30), login: "alex" } })
  })
  app.files["settings.json"] = { settings: [row(key, { name: "Items for one writer", value: "3" })] }
  await app.open("#/settings")
  await page.getByTestId("setting").filter({ hasText: "Items for one writer" }).locator("summary").click()
  const input = page.getByRole("spinbutton", { name: "New value for Items for one writer" })
  const retry = page.getByRole("button", { name: "Retry edit" })
  const search = page.getByRole("searchbox")
  await input.fill("4")
  await page.getByRole("button", { name: "Save edit" }).click()
  await expect(retry).toBeVisible()
  await page.route("**/settings.json", (route) => route.fulfill({ status: 503 }))
  await page.evaluate(() => window.dispatchEvent(new Event("focus")))
  await expect(page.getByText("Showing the last settings read.")).toBeVisible()
  await search.fill("unmatched")
  await expect(retry).toBeHidden()
  await search.fill("Items")
  await expect(input).toHaveValue("4")
  settingsUnreadable = true
  await page.evaluate(() => window.dispatchEvent(new Event("focus")))
  await expect(page.getByText("Saved edits could not be read.")).toBeVisible()
  const attempts = requests.length
  confirming = true
  await retry.click()
  await expect.poll(() => requests.length).toBe(attempts + 1)
  for (const attempt of requests) expect(attempt).toEqual(requests[0])
})

test("same-named settings fold together and keep their exact values in details", async ({ app, page }) => {
  const name = "Writer memory, bytes"
  app.files["settings.json"] = {
    settings: [
      row("hosts.json#hosts.sample.limit", { name, value: "4000000000", in_force: "unknown", running: null }),
      row("hosts.json#hosts.sample.other", { name, value: "8000000000", in_force: "unknown", running: null }),
    ],
    faults: ["Settings publication is switched off. PLANGRAPH_WEB_SETTINGS_WRITE is not set to 1."],
  }
  await app.open("#/settings?area=Places+and+limits")
  await expect(page.getByText("Running value known for 0 of 2")).toBeVisible()
  await expect(page.getByText("Settings cannot be changed on this page yet.")).toBeVisible()
  await expect(page.getByText(/PLANGRAPH_WEB_SETTINGS_WRITE/)).toBeHidden()
  await page.getByLabel("About changing settings").click()
  await expect(page.getByText(/PLANGRAPH_WEB_SETTINGS_WRITE/)).toBeVisible()
  const folded = page.getByText(`${name} (2)`, { exact: true })
  await expect(page.getByTestId("setting").filter({ visible: true })).toHaveCount(0)
  await folded.click()
  const four = page.getByTestId("setting").filter({ hasText: "4 GB" })
  await expect(four.getByRole("img", { name: "Not known" })).toHaveCount(0)
  await four.locator("summary").click()
  await expect(four.getByText("4000000000", { exact: true })).toBeVisible()
  await page.getByRole("searchbox").fill(name)
  await expect(page.getByTestId("setting").filter({ visible: true })).toHaveCount(2)
  if (page.viewportSize()!.width < 768) await expect(page.getByRole("combobox", { name: "Area" })).toBeHidden()
})
