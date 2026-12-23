// Plain phase names, and the place of the button that fits the graph.
import type { Page } from "@playwright/test"
import { harbourGroups, harbourItems, item, plan } from "./support/fixtures.ts"
import { painted } from "./support/painted.ts"
import { expect, noSidewaysOverflow, test, touchTargets } from "./support/test.ts"

const PROJECT = "#/project/harbour"
const phone = (page: Page) => (page.viewportSize()?.width ?? 0) < 640
const LONG = "Keep every record of the harbour in one place for good"

const titled = () => ({
  "plan.json": plan([...harbourItems(), item("harbour", "STORE", "open", "STORE", [], { title: LONG })]),
  "groups.json": {
    ...harbourGroups,
    phases: [
      ...harbourGroups.phases.map((p) => (p.phase === "STORE" ? { ...p, title: "Records" } : p.phase === "INDEX" ? { ...p, title: "Lookups" } : p)),
      { project: "harbour", phase: "WAS-STORE", group: "data", same_as: "STORE", title: "Not this one" },
    ],
  },
})

test("plain phase names stand in the box or list, the panel, the path, the search and the details", async ({ app, page }) => {
  app.files = titled()
  await app.open(`${PROJECT}?open=data`)
  const box = page.locator(`[data-testid="${phone(page) ? "phase-row" : "phase-node"}"][data-phase="STORE"]`)
  await expect(box.getByTestId("phase-title")).toHaveText("Records")
  await expect(box).toContainText("STORE")
  await expect(box).toHaveAttribute("title", LONG)
  if (phone(page)) await touchTargets(page)

  await app.open(`${PROJECT}?open=data&phase=WAS-STORE`)
  const panel = page.getByTestId("panel")
  await expect(panel.getByRole("heading", { level: 2 })).toHaveText("Records")
  await expect(panel.getByTestId("phase-key")).toHaveText("STORE")
  const path = page.getByTestId("path")
  await expect(path).toContainText("Records")
  await expect(path).toContainText("STORE")
  await expect(path).not.toContainText("Not this one")
  await noSidewaysOverflow(page)

  await app.open("#sel=harbour:STORE-2")
  await expect(page.getByTestId("details")).toContainText("Records")
  await expect(page.getByTestId("details")).toContainText("STORE")

  await page.getByRole("combobox").fill("records")
  await expect(page.getByRole("option").first()).toContainText("Records")
  await expect(page.getByRole("option").first()).toContainText("STORE")
})

/** Groups whose visible part lies under the button, when it is there. */
const underButton = (page: Page) =>
  page.evaluate(() => {
    const view = document.querySelector('[data-testid="graph"]')!.getBoundingClientRect()
    const button = document.querySelector('button[aria-label="Fit the graph"]')!.getBoundingClientRect()
    return [...document.querySelectorAll<HTMLElement>('[data-testid="graph"] .react-flow__node[data-id^="g:"]')]
      .filter((node) => {
        const r = node.getBoundingClientRect()
        const x = Math.min(r.right, view.right, button.right) - Math.max(r.left, view.left, button.left)
        const y = Math.min(r.bottom, view.bottom, button.bottom) - Math.max(r.top, view.top, button.top)
        return x > 0 && y > 0
      })
      .map((node) => node.dataset.id)
  })

test("the button that fits the graph covers no box, at first and after each group is opened", async ({ app, page }) => {
  const names = ["g0", "g1", "g2", "g3", "g4", "g5"]
  const phases = names.flatMap((g) => Array.from({ length: 7 }, (_, p) => ({ project: "harbour", phase: `${g}P${p}`, group: g })))
  app.files = {
    "plan.json": plan(phases.map((p) => item("harbour", `${p.phase}-1`, "open", p.phase))),
    "groups.json": { schema: 1, groups: names.map((id, i) => ({ id, name: `Group ${i}`, order: i })), phases },
  }
  await app.open(PROJECT)
  if (phone(page)) await page.getByRole("button", { name: "Show graph" }).click()
  await painted(page)
  await page.waitForTimeout(300)
  expect(await underButton(page)).toEqual([])
  for (const id of names) {
    await page.locator(`[data-box="g:${id}"]`).focus()
    await page.keyboard.press("Enter")
    await expect(page.locator(`[data-testid="group-area"][data-group="${id}"]`)).toBeVisible()
    await painted(page)
    await page.waitForTimeout(350)
    expect(await underButton(page), id).toEqual([])
  }
  await page.getByRole("button", { name: "Fit the graph" }).click()
  await noSidewaysOverflow(page)
  const size = (await page.getByRole("button", { name: "Fit the graph" }).boundingBox())!
  expect(Math.min(size.width, size.height)).toBeGreaterThanOrEqual(39.5)
})
