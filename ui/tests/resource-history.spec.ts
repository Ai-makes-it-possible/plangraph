import { expect, noSidewaysOverflow, test } from "./support/test.ts"

test("Now fetches one resource history with a gap and summaries", async ({ app, page }) => {
  app.files["agents.json"] = { hosts: [{
    host: "Lab", readable: true, agents: [],
    resources: { cores: { used: 4 }, memory_gb: { used: 12 } },
    disks: [{ name: "Work disk", used_gb: 92 }],
  }] }
  const tracks = [[1, 2, null, 4, 5], [10, 11, null, 12, 13], [90, 91, null, 92, 93]]
  app.files["resource-history.json"] = {
    start: 1798166400, step: 300,
    hosts: [{ index: 4, host: "Lab", cpu: tracks[0], memory: tracks[1], disks: [{ index: 0, values: tracks[2] }] }],
  }
  const reads: string[] = []
  page.on("request", (request) => {
    if (request.url().endsWith("/resource-history.json")) reads.push(request.url())
  })
  await app.open()
  await expect(page.getByTestId("project-row").first()).toBeVisible()
  expect(reads).toEqual([])
  await page.getByRole("link", { name: "Now", exact: true }).filter({ visible: true }).click()
  const host = page.getByTestId("host-card")
  await expect(host.getByText("Last 24 hours")).toBeVisible()
  await expect(host.getByRole("img", { name: "Processor load" }).locator("path")).toHaveCount(2)
  await expect(host.getByText(/Lowest 1 · Median 3 · Highest 5/)).toBeVisible()
  await expect(host.getByRole("img", { name: "Work disk" })).toBeVisible()
  expect(reads).toHaveLength(1)
  await noSidewaysOverflow(page)
})

test("Now matches host-less resource history from older releases by index", async ({ app, page }) => {
  app.files["agents.json"] = { hosts: [
    { host: "Yard", readable: true, agents: [] },
    { host: "Workshop", readable: true, agents: [], resources: { cores: { used: 6 } } },
  ] }
  app.files["resource-history.json"] = {
    start: 1798166400, step: 300,
    hosts: [{ index: 1, cpu: [2, 4, 6], memory: [], disks: [] }],
  }
  await app.open("#/now")
  const cards = page.getByTestId("host-card")
  await expect(cards).toHaveCount(2)
  await expect(cards.filter({ hasText: "Workshop" }).getByText(/Lowest 2 · Median 4 · Highest 6/)).toBeVisible()
  await expect(cards.filter({ hasText: "Yard" }).getByRole("img", { name: "Processor load" })).toHaveCount(0)
})
