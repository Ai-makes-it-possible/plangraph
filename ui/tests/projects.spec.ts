import { item, plan } from "./support/fixtures.ts"
import { expect, noSidewaysOverflow, test, touchTargets } from "./support/test.ts"

const items = [
  item("alpha", "A-1", "open", "SCREENS", [], { priority: 4 }),
  item("alpha", "A-2", "open", "SCREENS", [], { priority: 9 }),
  item("alpha", "A-3", "claimed", "SCREENS"),
  item("alpha", "A-4", "done", "SCREENS"),
  item("alpha", "A-5", "cancelled", "SCREENS"),
  item("field-notes", "F-1", "open", "NOTES"),
  item("harbour", "H-1", "open", "H"),
  item("harbour", "H-2", "open", "H"),
  item("harbour", "H-3", "open", "H"),
  item("paper-trail", "P-1", "done", "PAPER"),
]
const groups = {
  schema: 1,
  groups: [],
  projects: [{ project: "field-notes", order: 1, paused: "waits for the owner" }],
}

const names = (page: import("@playwright/test").Page) =>
  page.getByTestId("project-row").evaluateAll((rows) => rows.map((r) => r.getAttribute("data-project")))

test.beforeEach(({ app }) => {
  app.files = { "plan.json": plan(items), "groups.json": groups }
})

test("UI-FLOW-MODEL: one row per project with counts over the data", async ({ app, page }) => {
  await app.open()
  await expect(page.getByTestId("project-row")).toHaveCount(3)
  await expect(page.getByRole("heading", { name: /Your wishes/ })).toHaveCount(0)
  expect(await names(page)).toEqual(["field-notes", "harbour", "alpha"])
  const alpha = page.locator('[data-project="alpha"]')
  for (const [id, text] of [["open", "2"], ["running", "1"], ["done", "1"], ["deployed", "Not known"], ["priority", "9"]] as const) {
    await expect(alpha.getByTestId(id)).toHaveText(text)
  }
  await expect(alpha.getByRole("progressbar")).toHaveAttribute("aria-valuenow", "25")
  await expect(page.getByText("stalled")).toHaveCount(0)
  await noSidewaysOverflow(page)
  await touchTargets(page)
})

test("the project and its items distinguish deployment dispositions", async ({ app, page }) => {
  const dispositions = [["pending", "Merged"], ["deployed", "In production"], ["nothing_to_deploy", "Nothing to install"], ["unknown", "Not known"]] as const
  const done = dispositions.map(([deployment_status], i) => item("alpha", `DEP-${i}`, "done", "SCREENS", [], { deployment_status }))
  const total = { done: 4, merged: 1, deployed: 1, nothing_to_deploy: 1, unknown: 1 }
  const zero = { done: 0, merged: 0, deployed: 0, nothing_to_deploy: 0, unknown: 0 }
  app.files["plan.json"] = plan([...items.filter((entry) => entry.key !== "alpha:A-4"), ...done], {
    deployment_progress: { alpha: { total, phases: { SCREENS: total } }, harbour: { total: zero } },
  })
  await page.setViewportSize({ width: page.viewportSize()!.width === 1440 ? 1400 : page.viewportSize()!.width, height: page.viewportSize()!.height })
  await app.open()
  const cell = page.locator('[data-project="alpha"]').getByTestId("deployed")
  await expect(cell).toHaveText("1 recorded")
  await expect(cell).toHaveAttribute("title", "1 in production · 1 merged · 1 nothing to install · 1 not known")
  await expect(page.locator('[data-project="harbour"]').getByTestId("deployed")).toHaveText("0")
  await noSidewaysOverflow(page)
  await page.locator('[data-project="alpha"]').getByRole("link", { name: "alpha" }).click()
  await expect(page.getByTestId("project-deployment")).toHaveText("1 in production · 1 merged · 1 nothing to install · 1 not known")
  await noSidewaysOverflow(page)
  for (const [i, [, label]] of dispositions.entries()) {
    await app.open(`#/project/alpha?phase=SCREENS&item=DEP-${i}`)
    await expect(page.getByTestId("details").getByTestId("deployment-status")).toHaveText(label)
    await noSidewaysOverflow(page)
  }
})

test("a paused project visibly shows its reason in the list", async ({ app, page }) => {
  await app.open()
  const reason = page.locator('[data-project="field-notes"]').getByTestId("paused")
  await expect(reason).toHaveText("paused, waits for the owner")
  await expect(reason).toBeVisible()
})

test("finished projects stand behind a switch that is closed at first", async ({ app, page }) => {
  await app.open()
  const toggle = page.getByRole("button", { name: "Finished projects (1)" })
  await expect(toggle).toHaveAttribute("aria-expanded", "false")
  await expect(page.locator('[data-project="paper-trail"]')).toHaveCount(0)
  await toggle.click()
  await expect(page.locator('[data-project="paper-trail"]')).toBeVisible()
})

test("without groups.json the list still stands and says so", async ({ app, page }) => {
  delete app.files["groups.json"]
  // The script of the list is held back, as on a slow line: the note then stands before its list.
  let release!: () => void
  const held = new Promise<void>((done) => (release = done))
  await page.route("**/assets/ProjectList-*.js", async (route) => {
    await held
    await route.continue()
  })
  await app.open()
  await expect(page.getByTestId("groups-note")).toContainText("No data about groups yet")
  await expect(page.getByText("Loading the page…")).toBeVisible()
  release()
  await expect.poll(() => names(page)).toEqual(["harbour", "alpha", "field-notes"])
})

test("wishes come from the same plan and open inside their project", async ({ app, page }) => {
  const older = item("plangraph", "WISH-FLAP", "open", "BOX", ["alpha:A-4", "alpha:A-3"], {
    title: "Make a flap",
    description: 'His words: "Use paper" (01-03); "Make a flap" (12-31)\nHe sees: A paper flap.\nState 2031-01-05: Waiting for a sample.',
    done_criteria: "Check: Open the box. Or: his word.",
  })
  const later = item("plangraph", "WISH-LABEL", "open", "BOX", [], {
    title: "Add a label",
    description: 'His words: "Label the lid" (01-02)\nState 2031-01-05: Sketching.',
  })
  const missing = item("plangraph", "WISH-TRAY", "open", "BOX", [], { title: "Make a tray", description: "Project: unknown-area" })
  const done = item("plangraph", "WISH-CARD", "done", "BOX", [], { title: "Make a card" })
  const cancelled = item("plangraph", "WISH-DIVIDER", "cancelled", "BOX", [], {
    title: "Add a divider",
    description: "State 2031-01-05: Set aside.",
  })
  const gate = item("plangraph", "OWNER-WISHES", "open", "BOX", [later.key, missing.key, done.key, older.key, cancelled.key])
  const data = [...items, older, later, missing, done, cancelled]
  app.files["plan.json"] = plan([...data, gate])
  await app.open()

  await expect(page.getByRole("heading", { name: "Projects", exact: true })).toBeInViewport()
  await expect(page.getByRole("table", { name: "Open wishes" })).toHaveCount(0)
  await expect(page.getByRole("heading", { name: "Wishes", exact: true })).toHaveCount(0)
  await page.locator('[data-project="plangraph"]').getByRole("link", { name: "3 wishes" }).click()
  const toggle = page.getByRole("button", { name: "Wishes (3)", exact: true })
  await expect(toggle).toHaveAttribute("aria-expanded", "true")
  await page.reload()
  await expect(toggle).toHaveAttribute("aria-expanded", "true")
  const active = page.getByRole("table", { name: "Open wishes" })
  await expect(active.getByRole("link")).toHaveText(["Make a flap", "Add a label", "Make a tray"])
  const row = active.getByRole("row").filter({ hasText: "Make a flap" })
  await expect(row.getByText("Waiting for a sample.")).toBeVisible()
  await expect(row.getByText("1 of 2 done, 1 in work")).toBeVisible()
  const details = row.getByRole("button", { name: "Details for Make a flap" })
  await expect(details).toHaveAttribute("aria-expanded", "false")
  await expect(row.getByText("A paper flap.")).toBeHidden()
  await details.focus()
  await page.keyboard.press("Enter")
  await expect(details).toHaveAttribute("aria-expanded", "true")
  for (const text of ['"Use paper" (01-03); "Make a flap" (12-31)', "A paper flap.", "Open the box.", "2031-01-05", "Or: his word."]) {
    await expect(row.getByText(text, { exact: true })).toBeVisible()
  }

  const undated = active.getByRole("row").filter({ hasText: "Make a tray" })
  await expect(undated.getByText("Project unknown-area not known")).toBeVisible()
  await expect(undated.getByText("no work items yet")).toBeVisible()
  await undated.getByRole("button", { name: "Details for Make a tray" }).click()
  await expect(undated.getByText("not recorded", { exact: true })).toHaveCount(5)

  const finished = page.getByRole("button", { name: "Finished wishes (2)" })
  await expect(finished).toHaveAttribute("aria-expanded", "false")
  await expect(page.getByRole("link", { name: "Make a card" })).toBeHidden()
  await finished.click()
  const finishedTable = page.getByRole("table", { name: "Finished wishes" })
  await expect(finishedTable.getByRole("link", { name: "Make a card" })).toBeVisible()
  const cancelledRow = finishedTable.getByRole("row").filter({ hasText: "Add a divider" })
  await expect(cancelledRow.getByText("Cancelled", { exact: true })).toBeVisible()
  await expect(cancelledRow.getByText("Set aside.", { exact: true })).toBeVisible()
  await noSidewaysOverflow(page)
  await touchTargets(page)

  await page.keyboard.press("Escape")
  await expect(toggle).toHaveAttribute("aria-expanded", "false")
  await expect(active).toBeHidden()
  await expect(page.getByRole("button", { name: "Close wishes" })).toHaveCount(0)
  await expect(toggle).toBeFocused()
  await toggle.click()
  await active.getByRole("link", { name: "Make a flap" }).click()
  await expect(page.getByTestId("details")).toContainText("Make a flap")
  await expect(page.getByTestId("panel")).toBeFocused()

  const added = item("plangraph", "WISH-RIBBON", "open", "BOX", [], { title: "Tie a ribbon" })
  app.files["plan.json"] = plan([...data, added, { ...gate, depends_on: [...gate.depends_on, added.key] }])
  await app.open("#/project/plangraph?wishes=1")
  await page.reload()
  await expect(page.getByRole("button", { name: "Wishes (4)", exact: true })).toHaveAttribute("aria-expanded", "true")
  await expect(active.getByRole("link", { name: "Tie a ribbon" })).toBeVisible()
})

test("wide-screen wishes block keyboard access to the covered panel", async ({ app, page }) => {
  test.skip(page.viewportSize()!.width < 640, "The phone displays wishes as a separate view")
  const wish = item("alpha", "WISH-LABEL", "open", "SCREENS")
  const gate = item("plangraph", "OWNER-WISHES", "open", "BOX", [wish.key])
  app.files["plan.json"] = plan([...items, wish, gate])
  for (const [selection, label] of [["phase=SCREENS", "Close the list"], ["item=A-5", "Close the item"]] as const) {
    await app.open(`#/project/alpha?${selection}`)
    const panel = page.getByTestId("panel")
    const coveredClose = panel.getByLabel(label)
    await expect(coveredClose).toBeVisible()

    await page.getByRole("button", { name: "Wishes (1)" }).click()
    await expect(page.getByRole("button", { name: "Close wishes" })).toBeFocused()
    await expect(panel).toBeVisible()
    await page.keyboard.press("Shift+Tab")
    expect(await panel.evaluate((element) => element.contains(document.activeElement))).toBe(false)
    await coveredClose.evaluate((element) => (element as HTMLButtonElement).focus())
    await expect(coveredClose).not.toBeFocused()
    await page.getByTestId("unsorted").evaluate((element) => element.focus())
    await expect(page.getByTestId("unsorted")).not.toBeFocused()

    await page.keyboard.press("Escape")
    await expect(page.getByRole("button", { name: "Close wishes" })).toHaveCount(0)
    await expect(page.getByRole("button", { name: "Wishes (1)" })).toBeFocused()
    await coveredClose.focus()
    await expect(coveredClose).toBeFocused()
    await page.keyboard.press("Enter")
    await expect(panel).toHaveCount(0)
  }
})

test("wishes return focus to their exit destination", async ({ app, page }) => {
  const wish = item("alpha", "WISH-LABEL", "open", "SCREENS")
  const gate = item("plangraph", "OWNER-WISHES", "open", "BOX", [wish.key])
  app.files["plan.json"] = plan([...items, wish, gate])
  app.files["groups.json"] = {
    ...groups,
    groups: [{ id: "design", name: "Design", order: 1 }],
    phases: [{ project: "alpha", phase: "SCREENS", group: "design" }],
  }
  await app.open("#/project/alpha?phase=SCREENS&item=A-1&wishes=1")
  const close = page.getByRole("button", { name: "Close wishes" })
  const toggle = page.getByRole("button", { name: "Wishes (1)" })
  const panel = page.getByTestId("panel")
  await test.step("phase breadcrumb focuses the unmarked panel", async () => {
    await expect(close).toBeFocused()
    await page.getByRole("link", { name: "SCREENS" }).click()
    await expect(close).toHaveCount(0)
    await expect(page.getByTestId("details")).toHaveCount(0)
    await expect(panel).toBeFocused()
  })
  await test.step("the close button and Escape focus the Wishes button", async () => {
    await toggle.click()
    await expect(close).toBeFocused()
    await close.click()
    await expect(close).toHaveCount(0)
    await expect(toggle).toBeFocused()
    await toggle.click()
    await expect(close).toBeFocused()
    await page.keyboard.press("Escape")
    await expect(close).toHaveCount(0)
    await expect(toggle).toBeFocused()
  })
  await test.step("the header switch keeps focus even with a phase panel", async () => {
    await toggle.click()
    await expect(close).toBeFocused()
    await toggle.click()
    await expect(close).toHaveCount(0)
    await expect(panel).toBeVisible()
    await expect(toggle).toBeFocused()
  })
  await test.step("Back without a panel focuses the Wishes button", async () => {
    await page.getByRole("link", { name: "alpha", exact: true }).click()
    await expect(panel).toHaveCount(0)
    await toggle.click()
    await expect(close).toBeFocused()
    await page.goBack()
    await expect(close).toHaveCount(0)
    await expect(panel).toHaveCount(0)
    await expect(toggle).toBeFocused()
  })
})

test("many short wishes leave projects near the top on a phone", async ({ app, page }) => {
  const wishes = Array.from({ length: 28 }, (_, i) => item("plangraph", `WISH-${i}`, "open", "BOX", [], {
    title: `Fold sample ${i}`,
    description: `His words: "Fold a sample" (01-02)\nState 2031-01-05: ${"unbroken".repeat(30)}`,
  }))
  const gate = item("plangraph", "OWNER-WISHES", "open", "BOX", wishes.map((wish) => wish.key))
  app.files["plan.json"] = plan([...items, ...wishes, gate])
  await app.open()
  await expect(page.getByRole("table", { name: "Open wishes" })).toHaveCount(0)
  await expect(page.getByRole("heading", { name: "Projects", exact: true })).toBeInViewport()
  await page.getByRole("link", { name: "28 wishes" }).click()
  await expect(page.getByRole("table", { name: "Open wishes" }).getByRole("row")).toHaveCount(wishes.length)
  if (page.viewportSize()!.width < 640) {
    const graph = page.getByRole("button", { name: "Show graph" })
    await expect(graph).toBeHidden()
    await page.getByRole("button", { name: "Close wishes" }).click()
    await expect(graph).toBeVisible()
  }
  await noSidewaysOverflow(page)
})

test("project wish counts partition the gate and running work leaves the done bar empty", async ({ app, page }) => {
  const moved = item("plangraph", "WISH-MOVE", "open", "BOX", ["alpha:A-3"], { description: "Project: alpha" })
  const local = item("harbour", "WISH-LOCAL", "open", "H")
  const fallback = item("harbour", "WISH-FALLBACK", "open", "H", [], { description: "Project: nowhere" })
  const gate = item("plangraph", "OWNER-WISHES", "open", "BOX", [moved.key, local.key, fallback.key])
  app.files["plan.json"] = plan([...items, gate, moved, local, fallback])
  await app.open()
  const links = page.getByTestId("project-row").getByRole("link", { name: /^\d+ wish/ })
  await expect(links).toHaveCount(2)
  const texts = await links.allTextContents()
  expect(texts.reduce((sum, label) => sum + Number.parseInt(label, 10), 0)).toBe(gate.depends_on.length)
  await page.locator('[data-project="alpha"]').getByRole("link", { name: "1 wish", exact: true }).click()
  const alpha = page.getByRole("table", { name: "Open wishes" })
  await expect(alpha.getByRole("link")).toHaveText([moved.title])
  const bar = alpha.getByRole("progressbar")
  await expect(bar).toHaveAttribute("aria-valuenow", "0")
  expect(await bar.locator("div").evaluateAll((all) => all.every((part) => part.getBoundingClientRect().width === 0))).toBe(true)
  await expect(alpha.getByText("0 of 1 done, 1 in work")).toBeVisible()
  await app.open("#/project/harbour?wishes=1")
  const harbour = page.getByRole("table", { name: "Open wishes" })
  await expect(harbour.getByRole("link")).toHaveText([local.title, fallback.title])
  await expect(harbour.getByText("Project nowhere not known")).toBeVisible()
  await noSidewaysOverflow(page)
})

test("Escape closes the full title before wishes, item or phase", async ({ app, page }) => {
  const wish = item("alpha", "WISH-FLAP", "open", "SCREENS")
  const gate = item("plangraph", "OWNER-WISHES", "open", "BOX", [wish.key])
  app.files["plan.json"] = plan([...items, wish, gate])
  app.files["groups.json"] = {
    ...groups, groups: [{ id: "design", name: "Design" }],
    phases: [{ project: "alpha", phase: "SCREENS", group: "design" }],
  }
  for (const [selection, retained] of [
    ["?wishes=1", page.getByRole("button", { name: "Close wishes" })],
    ["?phase=SCREENS&item=A-1", page.getByTestId("details")],
    ["?phase=SCREENS", page.getByTestId("panel")],
  ] as const) {
    await app.open(`#/project/alpha${selection}`)
    await expect(retained).toBeVisible()
    const address = page.url()
    await page.getByRole("navigation", { name: "Path", exact: true }).locator('[aria-current="location"] button').click()
    const fullTitle = page.locator("[popover]:popover-open")
    await expect(fullTitle).toBeVisible()
    await page.keyboard.press("Escape")
    await expect(fullTitle).toHaveCount(0)
    await expect(retained).toBeVisible()
    await expect(page).toHaveURL(address)
  }
})

test("Escape closes wishes, items and phases without the popover selector", async ({ app, page }) => {
  await page.addInitScript(() => {
    const supports = CSS.supports.bind(CSS)
    CSS.supports = (...args: [string] | [string, string]) =>
      args[0].includes(":popover-open") ? false : args.length === 1 ? supports(args[0]) : supports(...args)
    const query = Document.prototype.querySelector
    Document.prototype.querySelector = function (selector: string) {
      if (selector.includes(":popover-open")) throw new DOMException("Unsupported selector", "SyntaxError")
      return query.call(this, selector)
    }
  })
  const wish = item("alpha", "WISH-FLAP", "open", "SCREENS")
  app.files["plan.json"] = plan([...items, wish, item("plangraph", "OWNER-WISHES", "open", "BOX", [wish.key])])
  app.files["groups.json"] = {
    ...groups, groups: [{ id: "design", name: "Design" }],
    phases: [{ project: "alpha", phase: "SCREENS", group: "design" }],
  }
  await app.open("#/project/alpha?phase=SCREENS&item=A-1&wishes=1")
  const wishes = page.getByRole("button", { name: "Close wishes" })
  const details = page.getByTestId("details")
  const phase = page.getByTestId("panel")
  await expect(wishes).toBeVisible()
  await page.keyboard.press("Escape")
  await expect(wishes).toBeHidden()
  await expect(details).toBeVisible()
  await page.keyboard.press("Escape")
  await expect(details).toBeHidden()
  await expect(phase).toBeVisible()
  await page.keyboard.press("Escape")
  await expect(phase).toBeHidden()
})

test("open wishes in hidden projects are counted and reachable by project", async ({ app, page }) => {
  const shown = item("alpha", "WISH-LABEL", "open", "SCREENS", [], { title: "Add a label" })
  const hidden = item("harbour", "WISH-FLAP", "open", "H", [], { title: "Make a flap" })
  const closed = item("harbour", "WISH-TRAY", "done", "H", [], { title: "Make a tray" })
  const gate = item("plangraph", "OWNER-WISHES", "open", "BOX", [shown.key, hidden.key, closed.key])
  app.files["plan.json"] = plan([...items, shown, hidden, closed, gate])
  app.files["groups.json"] = { ...groups, projects: [...groups.projects, { project: "harbour", hidden: true }] }
  await app.open()
  await expect(page.locator('[data-project="alpha"]').getByRole("link", { name: "1 wish" })).toBeVisible()
  await expect(page.locator('[data-project="harbour"]')).toHaveCount(0)
  const disclosure = page.getByText("1 wish in hidden projects", { exact: true })
  await disclosure.click()
  await page.getByRole("link", { name: "harbour · 1 wish" }).click()
  await expect(page.getByRole("table", { name: "Open wishes" }).getByRole("link", { name: "Make a flap" })).toBeVisible()
  app.files["plan.json"] = plan([...items, shown, closed, { ...gate, depends_on: [shown.key, closed.key] }])
  await app.open()
  await page.reload()
  await expect(page.locator('[data-project="alpha"]').getByRole("link", { name: "1 wish" })).toBeVisible()
  await expect(disclosure).toHaveCount(0)
})
