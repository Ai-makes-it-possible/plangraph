/** Who is signed in, the way to change that, and the profile of the login. */
import type { Page } from "@playwright/test"
import { item, plan } from "./support/fixtures.ts"
import { Stub } from "./support/owner.ts"
import { extra, items } from "./support/questions.ts"
import { chooseSettingsArea, expect, noSidewaysOverflow, test } from "./support/test.ts"

const SIGN_OUT = "https://auth.example.invalid/logout"

let service: Stub

test.beforeEach(async ({ app, page }) => {
  const file = items()
  app.files = {
    "plan.json": plan([...file, item("quarry", "Q-STONE", "open", "STONE")], extra),
    "groups.json": { schema: 1, groups: [], projects: [{ project: "quarry", name: "Stone works" }] },
  }
  service = new Stub()
  service.items = structuredClone(file)
  service.signOut = SIGN_OUT
  await service.attach(page)
})
test.afterEach(() => {
  expect(service.wrong).toEqual([])
})

const user = (page: Page, name: string) => page.getByRole("button", { name: `Signed in as ${name}`, exact: true })
const panel = (page: Page) => page.getByTestId("user-panel")
const colour = (page: Page) => page.evaluate(() => getComputedStyle(document.body).backgroundColor)
const posted = () => service.posts.filter((post) => post.path === "profile").map(({ body: { request_id: _, ...body } }) => body)

async function save(page: Page, colours: "system" | "light" | "dark", name?: string) {
  if (name !== undefined) await panel(page).getByLabel("Shown name").fill(name)
  await panel(page).getByLabel("Colours").selectOption(colours)
  await panel(page).getByRole("button", { name: "Save profile" }).click()
  await expect(page.getByTestId("profile-status")).toHaveText("Saved")
}

test("the page names who is signed in and offers to change the user", async ({ app, page }) => {
  await app.open("#/questions")
  await expect(page.getByTestId("user-name")).toHaveText("alex")
  await user(page, "alex").click()
  await expect(panel(page)).toContainText("Signed in as alex")
  const back = await panel(page).getByRole("link", { name: "Change user" }).getAttribute("href")
  expect(back).toBe(`${SIGN_OUT}?rd=${encodeURIComponent(page.url())}`)
  await page.keyboard.press("Escape")
  await expect(panel(page)).toHaveCount(0)
})

test("a profile gives the shown name and the colours, also after a reload", async ({ app, page }) => {
  await page.emulateMedia({ colorScheme: "dark" })
  await app.open()
  await expect(page.getByTestId("user-name")).toHaveText("alex")
  const dark = await colour(page)
  await page.emulateMedia({ colorScheme: "light" })
  const light = await colour(page)
  expect(light).not.toBe(dark)

  await user(page, "alex").click()
  await save(page, "dark", "Al")
  await expect(page.getByTestId("user-name")).toHaveText("Al")
  await expect.poll(() => colour(page)).toBe(dark)
  await expect(panel(page)).toContainText("(alex)")
  expect(posted()).toEqual([{ name: "Al", colours: "dark", order: [], replaces: 0 }])

  await page.reload()
  await expect(page.getByTestId("user-name")).toHaveText("Al")
  await expect.poll(() => colour(page)).toBe(dark)

  await page.emulateMedia({ colorScheme: "dark" })
  await user(page, "Al").click()
  await save(page, "light")
  await expect.poll(() => colour(page)).toBe(light)
  await save(page, "system")
  await expect.poll(() => colour(page)).toBe(dark)
})

test("a saved profile language formats Now dates and telemetry measures", async ({ app, page }) => {
  if (page.viewportSize()?.width === 1440) await page.setViewportSize({ width: 1400, height: 900 })
  const since = 1893588000
  app.files["project-progress.json"] = {
    findings: [{ project: "harbour", cause: "No writer session", since }],
    unread: [],
  }
  app.files["telemetry.json"] = {
    today: 1893542400,
    charts: [{
      id: "fixture", title: "Fixture measure", unit: "items", source: "Fixture source",
      step: 86400, through: since, missing: "No observation", reason: null,
      series: [{ values: [{ at: 1893542400, value: 1234.5, samples: 1500 }] }],
    }],
  }
  await app.open("#/settings")
  await chooseSettingsArea(page, "Your profile")
  await page.getByLabel("Profile language for dates and numbers").fill("de-DE")
  await page.getByRole("button", { name: "Save language" }).click()
  await expect(page.getByRole("status").filter({ hasText: "Language saved" })).toBeVisible()
  expect(service.profile?.language).toBe("de-DE")
  await page.getByRole("link", { name: "Now", exact: true }).filter({ visible: true }).click()
  const localized = new Intl.DateTimeFormat("de-DE", { dateStyle: "medium", timeStyle: "short", timeZone: "UTC" }).format(since * 1000)
  await page.getByRole("region", { name: "Project progress" }).locator("summary").click()
  await expect(page.getByRole("region", { name: "Project progress" }).locator("time")).toHaveText(`${localized} UTC`)
  await noSidewaysOverflow(page)
  await page.getByRole("link", { name: "Telemetry", exact: true }).filter({ visible: true }).click()
  await page.getByRole("button", { name: "Export Fixture measure" }).click()
  await expect(page.getByRole("cell", { name: "1.234,5", exact: true })).toBeVisible()
  await expect(page.getByRole("cell", { name: "1.500", exact: true })).toBeVisible()
})

test("a reader sees their projects and keeps their order", async ({ app, page }) => {
  service.canWrite = false
  service.login = "guest"
  service.reader = ["harbour", "quarry"]
  await app.open()
  await user(page, "guest").click()
  await expect(panel(page)).toContainText("You can read: harbour, Stone works.")
  await panel(page).getByRole("button", { name: "Move Stone works up" }).click()
  await save(page, "system")
  expect(posted()).toEqual([{ name: "", colours: "system", order: ["quarry", "harbour"], replaces: 0 }])
  await page.reload()
  await user(page, "guest").click()
  await expect(panel(page).getByTestId("profile-project")).toHaveText(["Stone works", "harbour"])
  // The same order is the order of the list of projects.
  const rows = page.getByRole("table", { name: "Projects", exact: true }).getByTestId("project-row")
  await expect(rows.nth(0)).toHaveAttribute("data-project", "quarry")
  await expect(rows.nth(1)).toHaveAttribute("data-project", "harbour")
})

test("no profile is offered to a login without rights", async ({ app, page }) => {
  service.canWrite = false
  service.login = "nobody"
  service.signOut = undefined
  await app.open()
  await user(page, "nobody").click()
  await expect(panel(page)).toContainText("Signed in as nobody")
  await expect(panel(page).getByRole("link")).toHaveCount(0)
  await expect(panel(page).getByRole("button", { name: "Save profile" })).toHaveCount(0)
})

test("on a phone the way to the user is there and nothing overflows", async ({ app, page }) => {
  await page.setViewportSize({ width: 390, height: 780 })
  await app.open()
  await expect(user(page, "alex")).toBeVisible()
  await expect(page.getByTestId("user-name")).toBeHidden()
  await user(page, "alex").click()
  await expect(panel(page).getByRole("button", { name: "Save profile" })).toBeVisible()
  const box = (await panel(page).boundingBox())!
  expect(box.x).toBeGreaterThanOrEqual(0)
  expect(box.x + box.width).toBeLessThanOrEqual(390)
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390)
})

/** The tab hears who is signed in now. */
const focus = async (page: Page) => {
  const read = page.waitForResponse(/next\/api\/state/)
  await page.evaluate(() => dispatchEvent(new Event("focus")))
  await read
}
/** A reader takes the tab over: the login proxy's session is theirs now. */
function becomes(login: string, given: string[], profile?: Stub["profile"]) {
  service.become(login)
  Object.assign(service, { canWrite: false, reader: given, profile })
}
const shownName = (page: Page) => panel(page).getByLabel("Shown name")
const rows = (page: Page) => page.getByRole("table", { name: "Projects", exact: true }).getByTestId("project-row")

test("a save made for one login is not stored under the next", async ({ app, page }) => {
  becomes("guest", ["harbour"])
  await app.open()
  await user(page, "guest").click()
  await shownName(page).fill("Gee")
  // The session changes and the tab has not heard of it.
  becomes("other", ["quarry"])
  await panel(page).getByRole("button", { name: "Save profile" }).click()
  await expect(user(page, "other")).toBeVisible()
  expect(service.posts.map((post) => [post.path, post.login])).toEqual([["profile", "guest"]])
  expect(service.profile).toBeUndefined()
})

test("the profile says who can read it", async ({ app, page }) => {
  becomes("guest", ["harbour"])
  await app.open()
  await user(page, "guest").click()
  await expect(panel(page)).toContainText("The owner and the owner’s agents can read this profile. No reader sees another’s.")
})

test("an open form is dropped when another reader takes the tab", async ({ app, page }) => {
  becomes("guest", ["harbour", "quarry"])
  await app.open()
  await user(page, "guest").click()
  await shownName(page).fill("Gee’s own words")
  becomes("other", ["quarry"], { name: "Oz", colours: "light", order: [], seq: 7 })
  await focus(page)
  await expect(user(page, "Oz")).toBeVisible()
  await expect(panel(page)).toHaveCount(0)
  await user(page, "Oz").click()
  await expect(shownName(page)).toHaveValue("Oz")
  await save(page, "light")
  expect(posted()).toEqual([{ name: "Oz", colours: "light", order: ["quarry"], replaces: 7 }])
})

test("a form keeps the revision it was taken from, and overwrites nothing saved meanwhile", async ({ app, page }) => {
  service.profile = { name: "Al", colours: "system", order: [], seq: 3 }
  await app.open()
  await user(page, "Al").click()
  await panel(page).getByLabel("Colours").selectOption("dark")
  // Another tab of the same login saves a new name.
  service.profile = { name: "Alexis", colours: "system", order: [], seq: 5 }
  await focus(page)
  await panel(page).getByRole("button", { name: "Save profile" }).click()
  await expect(page.getByTestId("profile-status")).toHaveText("Not saved: the profile was changed meanwhile")
  expect(posted()).toEqual([{ name: "Al", colours: "dark", order: [], replaces: 3 }])
  expect(service.profile.name).toBe("Alexis")
  // The form then holds what is saved, and a new choice replaces that.
  await expect(shownName(page)).toHaveValue("Alexis")
  await save(page, "dark")
  expect(service.profile).toMatchObject({ name: "Alexis", colours: "dark" })
})

test("a project taken back leaves the open form and what it saves", async ({ app, page }) => {
  becomes("guest", ["harbour", "quarry"], { name: "", colours: "system", order: ["quarry"], seq: 4 })
  await app.open()
  await user(page, "guest").click()
  await expect(panel(page).getByTestId("profile-project")).toHaveText(["Stone works", "harbour"])
  service.reader = ["harbour"]
  await focus(page)
  await expect(panel(page)).toContainText("You can read: harbour.")
  await save(page, "system", "Gee")
  expect(posted()).toEqual([{ name: "Gee", colours: "system", order: ["harbour"], replaces: 4 }])
})

for (const stillReader of [true, false]) {
  test(`the same login drops old data when ${stillReader ? "a project grant" : "reader status"} is revoked`, async ({ app, page }) => {
    const granted = items().filter((item) => item.project === "harbour")
    const quarry = item("quarry", "Q-STONE", "open", "STONE")
    const cached = "plangraph-ui.question:quarry:Q-STONE"
    app.files["plan.json"] = plan([...granted, quarry], extra)
    becomes("guest", ["harbour", "quarry"])
    await page.addInitScript((key) => {
      sessionStorage.setItem("plangraph-ui.learned-by", "guest")
      sessionStorage.setItem(key, JSON.stringify({ title: "Former project wording" }))
    }, cached)
    await app.open("#/projects")
    await expect(user(page, "guest")).toBeVisible()
    await expect(rows(page)).toHaveCount(2)
    expect(await page.evaluate((key) => sessionStorage.getItem(key), cached)).not.toBeNull()

    service.reader = stillReader ? ["harbour"] : undefined
    app.files["plan.json"] = stillReader ? plan(granted, extra) : undefined
    app.files["groups.json"] = stillReader ? { schema: 1, groups: [], projects: [{ project: "harbour", name: "Harbour works" }] } : undefined
    await focus(page)

    if (stillReader) {
      await expect(rows(page)).toHaveCount(1)
      await expect(rows(page)).toHaveAttribute("data-project", "harbour")
      await expect(rows(page)).toContainText("Harbour works")
    } else {
      await expect(page.getByText("No data about the plan yet.")).toBeVisible()
    }
    await expect(user(page, "guest")).toBeVisible()
    await expect(page.locator("body")).not.toContainText("Stone works")
    expect(await page.evaluate((key) => sessionStorage.getItem(key), cached)).toBeNull()
  })
}

test("the files of the former login are dropped before the next is shown", async ({ app, page }) => {
  await app.open("#/projects")
  await expect(rows(page)).toHaveCount(3)
  // The web server gives each login its own files.
  app.files = { ...app.files, "plan.json": plan([item("quarry", "Q-STONE", "open", "STONE")], extra) }
  becomes("guest", ["quarry"])
  await focus(page)
  await expect(rows(page)).toHaveCount(1)
  await expect(rows(page)).toHaveAttribute("data-project", "quarry")
  await expect(page.locator("body")).not.toContainText("harbour")
})

test("a question learned by one login is not kept for the next, also over a reload", async ({ app, page }) => {
  const learned = () => page.evaluate(() => Object.keys(sessionStorage).filter((key) => key.startsWith("plangraph-ui.question:")))
  await app.open("#/questions/harbour:Q-COLOUR")
  await expect(page.getByTestId("question-view")).toBeVisible()
  // The keeper holds a newer question than the plan file; the refused save shows it to the page.
  service.items.find((i) => i.key === "harbour:Q-COLOUR")!.title = "Only the owner may see this wording"
  await page.getByLabel("In your own words").fill("My answer")
  await page.getByRole("button", { name: "Save answer", exact: true }).click()
  await expect.poll(learned).toHaveLength(1)
  becomes("guest", ["quarry"])
  await page.reload()
  await expect(user(page, "guest")).toBeVisible()
  await expect.poll(learned).toEqual([])
  await expect(page.locator("body")).not.toContainText("Only the owner may see this wording")
})

for (const login of ["alex", "guest"]) {
  test(`the menu of ${login} follows header forwarding without reloading`, async ({ app, page }) => {
    service.forwardLogin = false
    service.login = login
    if (login === "guest") {
      service.canWrite = false
      service.reader = ["harbour"]
    }
    const first = page.waitForRequest("**/next/api/state")
    await app.open("#/questions/harbour:Q-COLOUR")
    expect(await (await first).headerValue("Plangraph-Login")).not.toBeNull()
    await user(page, login).click()
    await expect(panel(page)).toContainText("Profile not set up yet")
    if (login !== "alex") await expect(panel(page)).toContainText("Saving is not set up yet")
    await expect(shownName(page)).toHaveCount(0)
    await expect(panel(page).getByRole("button", { name: "Save profile" })).toHaveCount(0)
    const answer = page.getByRole("button", { name: "Save answer", exact: true })
    if (login !== "alex") await expect(answer).toHaveCount(0)

    service.forwardLogin = true
    await focus(page)
    await expect(panel(page)).not.toContainText("not set up yet")
    await expect(shownName(page)).toBeVisible()
  })
}

test("the owner's answer saves through a sidecar that drops the login header", async ({ app, page }) => {
  service.forwardLogin = false
  await app.open("#/questions/harbour:Q-COLOUR")
  await page.getByLabel("In your own words").fill("Keep the answer")
  await page.getByRole("button", { name: "Save answer", exact: true }).click()
  await expect(page.getByTestId("answer-status")).toContainText("Saved under your login, alex")
  expect(service.posts[0]?.login).toBeUndefined()
  expect(service.answers["harbour:Q-COLOUR"]?.text).toBe("Keep the answer")
})
