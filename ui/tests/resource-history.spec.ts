import { expect, noSidewaysOverflow, test } from "./support/test.ts"

test("Now fetches one resource history with a gap and summaries", async ({ app, page }) => {
  app.files["agents.json"] = { hosts: [{
    host: "Lab", readable: true, agents: [],
    resources: { cores: { used: 4 }, memory_gb: { used: 12 }, disk_gb: { used: 92, allowed: 96, total: 100 }, places: { used: 0, allowed: 8 } },
    disks: [{ name: "Work disk", used_gb: 92, free_gb: 8, total_gb: 100 }],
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
  await expect(host.getByTestId("host-details")).not.toHaveAttribute("open", "")
  const reading = host.getByTestId("load").getByText("92 of 100 GiB", { exact: true })
  await expect(reading).toBeVisible()
  await expect(reading).toHaveClass(/text-warn/)
  await host.getByTestId("host-details").locator("summary").click()
  const places = host.getByRole("progressbar", { name: "Places used of what is allowed" })
  await expect(places).toHaveAttribute("aria-valuenow", "0")
  await expect(places).toHaveAttribute("aria-valuetext", "0 of 8 places")
  await expect(places).toHaveClass(/rounded-full/)
  await expect(host.getByText(/Lowest 1 cores · Median 3 cores · Highest 5 cores/)).toBeVisible()
  await expect(host.getByText(/Lowest 10 GiB · Median 11.5 GiB · Highest 13 GiB/)).toBeVisible()
  await expect(host.getByText("Disk 92 of 96 GiB disk, machine has 100 GiB", { exact: true })).toBeVisible()
  await expect(host.getByTestId("disk-detail")).toContainText("92 GiB used, 8 GiB free of 100 GiB")
  await expect(host.getByText("Work disk · Lowest 90 GiB · Median 91.5 GiB · Highest 93 GiB", { exact: true })).toBeVisible()
  await expect(host.getByRole("img", { name: "Work disk" })).toBeVisible()
  expect(reads).toHaveLength(1)
  await noSidewaysOverflow(page)
})

test("Now warns and scales the disk bar using the first known limit", async ({ app, page }) => {
  const cases = [
    { host: "Birch", used: 89, allowed: 200, total: 100, warns: false },
    { host: "Cedar", used: 90, allowed: 200, total: 100, warns: true },
    { host: "Maple", used: 89, allowed: 100, total: 200, warns: false },
    { host: "Willow", used: 90, allowed: 100, total: 200, warns: true },
    { host: "Rowan", used: 89, allowed: 100, total: null, warns: false },
    { host: "Alder", used: 90, allowed: 100, total: null, warns: true },
    { host: "Aspen", used: 89, allowed: null, total: 100, warns: false },
    { host: "Beech", used: 90, allowed: null, total: 100, warns: true },
    { host: "Holly", used: 20, allowed: 0, total: 100, warns: true, percent: 100 },
    { host: "Laurel", used: 0, allowed: 0, total: 100, warns: false },
  ]
  app.files["agents.json"] = { hosts: cases.map(({ host, used, allowed, total }) => ({
    host, readable: true, agents: [], resources: { disk_gb: { used, allowed, total } },
  })) }
  await app.open("#/now")
  for (const { host, used, allowed, total, warns, percent = used } of cases) {
    const load = page.getByTestId("host-card").filter({ has: page.getByRole("heading", { name: host, exact: true }) }).getByTestId("load")
    const capacity = total !== null && (allowed === null || total <= allowed)
    await expect(load.getByRole("progressbar", { name: capacity ? "Disk used of drive capacity" : "Disk used of what is allowed" }))
      .toHaveAttribute("aria-valuenow", String(percent))
    await expect(load.getByText(`${used} of ${capacity ? total : allowed} GiB`, { exact: true })).toHaveClass(warns ? /text-warn/ : /text-muted-foreground/)
  }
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
  await cards.filter({ hasText: "Workshop" }).getByTestId("host-details").locator("summary").click()
  await expect(cards.filter({ hasText: "Workshop" }).getByText(/Lowest 2 cores · Median 4 cores · Highest 6 cores/)).toBeVisible()
  await expect(cards.filter({ hasText: "Yard" }).getByRole("img", { name: "Processor load" })).toHaveCount(0)
})

test("Now keeps seven labelled and contrasted lines ahead of closed Details", async ({ app, page }) => {
  const disks = ["Bench", "Drawer", "Tray", "Shelf", "Box"].map((name) => ({ name, used_gb: 91, free_gb: 9, total_gb: 100 }))
  const values = [8, 9, null, 9, 9]
  app.files["agents.json"] = { hosts: [{
    host: "Workshop", readable: true, agents: [], disks,
    resources: { cores: { used: 9, allowed: 10 }, memory_gb: { used: 9.5, allowed: 12.2 } },
    limited_by_drive: "D:",
  }, { host: "Annex", readable: false, agents: [], reason: "timeout" }] }
  app.files["resource-history.json"] = { hosts: [{
    index: 0, host: "Workshop", cpu: values, memory: values, disks: disks.map((_, index) => ({ index, values })),
  }] }
  await app.open("#/now")
  const card = page.getByTestId("host-card").filter({ hasText: "Workshop" })
  await expect(card.getByText("Limited by drive D:")).toBeVisible()
  await expect(card.getByTestId("host-details")).not.toHaveAttribute("open", "")
  expect(await card.evaluate((node) => !!(node.querySelector("svg[role=img]")!.compareDocumentPosition(node.querySelector('[data-testid="host-details"]')!) & Node.DOCUMENT_POSITION_FOLLOWING))).toBe(true)
  const lines = card.getByRole("img").filter({ has: page.locator("path[stroke]") })
  await expect(lines).toHaveCount(7)
  for (const label of ["Processor load", "Memory used", ...disks.map(({ name }) => name)]) {
    await expect(card.getByRole("img", { name: label, exact: true })).toBeVisible()
  }
  for (const colorScheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme })
    const tones = await lines.evaluateAll((nodes) => {
      const canvas = document.createElement("canvas")
      canvas.width = canvas.height = 1
      const brush = canvas.getContext("2d")!
      const brightness = (color: string) => {
        brush.fillStyle = color
        brush.fillRect(0, 0, 1, 1)
        const [r, g, b] = Array.from(brush.getImageData(0, 0, 1, 1).data).slice(0, 3).map((channel) => {
          const s = channel / 255
          return s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4
        })
        return 0.2126 * r! + 0.7152 * g! + 0.0722 * b!
      }
      return nodes.map((svg) => {
        const ink = getComputedStyle(svg.querySelector("path")!).stroke
        const a = brightness(ink)
        const b = brightness(getComputedStyle(svg.closest("section")!).backgroundColor)
        return { ink, contrast: (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05) }
      })
    })
    expect(new Set(tones.map(({ ink }) => ink)).size).toBe(7)
    expect(tones.every(({ contrast }) => contrast >= 3)).toBe(true)
  }
  const unread = page.getByTestId("host-card").filter({ hasText: "Annex" })
  await expect(unread.getByText("No result came in time.")).toBeVisible()
  await expect(unread.getByTestId("load").getByText("Processor load")).toBeVisible()
  await noSidewaysOverflow(page)
})
