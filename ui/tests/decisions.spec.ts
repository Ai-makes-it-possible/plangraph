import { item, plan } from "./support/fixtures.ts"
import { expect, noSidewaysOverflow, test, touchTargets } from "./support/test.ts"

test("V-DEC-1: Decisions uses recorded attribution and links back to published items", async ({ app, page }) => {
  const unknown = item("orchard", "MULCH", "done", null, [], {
    evidence: [{ kind: "decision", at: "2030-04-02T10:00:00Z", ref: { id: "D-3", attribute: "agent" } }],
  })
  const owner = item("orchard", "TREES", "done", null, [], { answer: { text: "Use pears", decision_id: "D-1" } })
  const agent = item("garden", "BEDS", "done", null)
  app.files = { "plan.json": plan([unknown, owner, agent], {
    decision_text: { "D-3": "Owner Alice approved compost." },
    decisions: [
      { id: "D-1", text: "Plant pear trees", attribute: "human", actor: "Fixture owner", timestamp: "2030-04-03T14:30:00Z" },
      { id: "D-2", text: "Rotate beds", attribute: "agent", actor: "Fixture agent", timestamp: "2030-04-05T08:00:00Z", items: ["garden:BEDS"] },
    ],
  }) }
  if (page.viewportSize()!.width === 1440) await page.setViewportSize({ width: 1400, height: 900 })
  await app.open()
  await page.getByRole("navigation", { name: "Pages" }).getByRole("link", { name: "Decisions" }).click()
  const decisions = page.getByTestId("decision-row")
  await expect(decisions).toHaveCount(3)
  await expect(decisions.filter({ hasText: "D-1" }).getByTestId("attribution")).toHaveText("Owner · Fixture owner")
  await expect(decisions.filter({ hasText: "D-2" }).getByTestId("attribution")).toHaveText("Agent · Fixture agent")
  await expect(decisions.filter({ hasText: "D-3" }).getByTestId("attribution")).toHaveText("Not recorded")
  await noSidewaysOverflow(page)
  await touchTargets(page)

  await page.getByRole("combobox", { name: "Project", exact: true }).selectOption("orchard")
  await expect(decisions).toHaveCount(2)
  const attribution = page.getByRole("combobox", { name: "Decided by", exact: true })
  await attribution.selectOption("unknown")
  await expect(decisions).toHaveCount(1)
  await expect(decisions).toContainText("D-3")
  await page.getByLabel("From").fill("2030-04-03")
  await expect(decisions).toHaveCount(0)
  await expect(page.getByText("No decisions match these filters.")).toBeVisible()
  await attribution.selectOption("human")
  await page.getByLabel("Through").fill("2030-04-03")
  await page.getByLabel("Search decisions").fill("pear")
  await expect(decisions).toHaveCount(1)
  const filtered = page.url()
  await page.reload()
  await expect(decisions).toHaveCount(1)
  await expect(page.getByLabel("Search decisions")).toHaveValue("pear")
  await decisions.getByRole("link", { name: "D-1" }).click()
  await expect(page).toHaveURL(/#\/decisions\/D-1/)
  await page.reload()
  await expect(page.getByRole("heading", { name: "D-1", exact: true })).toBeVisible()
  await expect(page.getByText("2030-04-03 14:30 UTC")).toBeVisible()
  await noSidewaysOverflow(page)
  await page.getByRole("link", { name: "orchard:TREES" }).click()
  await expect(page.getByTestId("details")).toHaveAttribute("data-key", "orchard:TREES")
  await page.goBack()
  await expect(page.getByRole("heading", { name: "D-1", exact: true })).toBeVisible()
  await page.goBack()
  await expect(page).toHaveURL(filtered)
  await expect(decisions).toHaveCount(1)
})
