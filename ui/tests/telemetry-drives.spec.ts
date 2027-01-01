import { expect, noSidewaysOverflow, test } from "./support/test.ts"

test("Drives keeps all computers and reports Windows caps and missing values in both themes", async ({ app, page }) => {
  const stamp = "2026-12-25T00:00:00Z"
  app.files["agents.json"] = { generated_at: stamp, hosts: [
    { host: "tower-1", readable: true, disks: [
      { name: "unread", reason: "timeout" },
      { name: "near", used_gb: 92, free_gb: 8, total_gb: 100, limit_gb: 10 },
    ] },
    { host: "ws-build", readable: true, disks: [
      { name: "guest", used_gb: 40, free_gb: 50, total_gb: 100, limit_gb: 5, backing_drive: "E:", usable_free_gb: 12 },
    ] },
    { host: "dell-build", readable: true, disks: [{ name: "legacy", used_gb: 1, free_gb: 8, total_gb: 9 }] },
    { host: "coding-vm", readable: false, reason: "timeout", disks: null },
  ] }
  const today = 1798156800
  app.files["telemetry.json"] = { today, charts: [
    { id: "disk", title: "Disk used", unit: "GiB", source: "Fixture", through: today,
      series: [{ computer: "tower-1", label: "Disk 2", values: [{ at: today, value: 92, samples: 1 }] }] },
  ], drive_forecasts: { inventory_at: stamp, hosts: [
    { host: "tower-1", disks: [{ index: 1, status: "reached" }] },
    { host: "ws-build", disks: [{ index: 0, status: "date", at: today + 2 * 86400 }] },
  ] } }
  await app.open("#/telemetry")
  const drives = page.getByRole("region", { name: "Drives", exact: true })
  const chart = page.getByRole("region", { name: "Disk used", exact: true })
  for (const scheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme: scheme })
    for (const host of ["tower-1", "ws-build", "dell-build", "coding-vm"]) {
      await expect(drives.getByRole("heading", { name: host, exact: true })).toBeVisible()
    }
    await expect(drives.getByText("not measured", { exact: true }).first()).toBeVisible()
    await expect(drives.getByText("not set", { exact: true }).first()).toBeVisible()
    await expect(drives.getByText("Keep-free mark reached", { exact: true })).toBeVisible()
    await expect(drives.getByText("12 GiB", { exact: true })).toBeVisible()
    await expect(drives.getByText("on Windows drive E:", { exact: true })).toBeVisible()
    await expect(drives.getByText("50 GiB free inside Linux, keeps 5 GiB there", { exact: true })).toBeVisible()
    await expect(drives.getByText("Reaches the limit about 27 December", { exact: true })).toBeVisible()
    await expect(drives.getByRole("heading", { name: "coding-vm" }).locator("..")).toContainText(/No result came in time/i)
    expect(await drives.evaluate((a, b) => !!(a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING), await chart.elementHandle())).toBe(true)
    await chart.getByLabel("About Disk used").press("Enter")
    await expect(chart.getByText("Free 8 GiB · Keep free 10 GiB")).toBeVisible()
    await chart.getByLabel("About Disk used").press("Enter")
    await noSidewaysOverflow(page)
  }
})

test("drive rows align on wide screens and fit four labeled readings on phones", async ({ app, page }) => {
  const today = 1798156800
  const stamp = "2026-12-25T00:00:00Z"
  const disk = { used_gb: 28, free_gb: 57.6, total_gb: 100, limit_gb: 4 }
  app.files["agents.json"] = { generated_at: stamp, hosts: [
    { host: "tower-1", readable: true, disks: [
      { name: "soon", ...disk, backing_drive: "G:", usable_free_gb: 57.6 },
      { name: ".cache", watched: true, reason: "missing" },
      { name: "offline", profiled: true, reason: "missing" },
    ] },
    { host: "ws-build", readable: true, disks: [{ name: "later", ...disk }] },
  ] }
  app.files["telemetry.json"] = { today, generated_at: today, charts: [],
    drive_forecasts: { inventory_at: stamp, hosts: [
      { host: "tower-1", disks: [{ index: 0, status: "date", at: today + 30 * 86400 }] },
      { host: "ws-build", disks: [{ index: 0, status: "date", at: today + 31 * 86400 }] },
    ] } }

  await page.clock.setFixedTime(new Date(stamp))
  await app.open("#/telemetry")
  const drives = page.getByRole("region", { name: "Drives", exact: true })
  const row = (name: string) => drives.getByRole("listitem").filter({ has: page.getByRole("heading", { name, exact: true }) })
  await expect(row("soon")).toBeVisible()
  await expect(row(".cache")).toHaveCount(0)
  await expect(row("offline")).toContainText("A file or folder")
  const warning = row("soon").getByText(/^Reaches the limit about/)
  await expect(warning).toBeVisible()
  expect(await warning.evaluate((label) => label.closest(".text-warn") !== null)).toBe(true)
  expect(await row("later").getByText(/^Reaches the limit about/).evaluate((label) => label.closest(".text-warn") !== null)).toBe(false)
  expect(await row("soon").getByRole("term").allTextContents()).toEqual(["Used", "Free", "Size", "Keep free"])

  const boxes = async (name: string) => {
    const entry = row(name)
    const cells = [
      entry.getByRole("heading", { name, exact: true }),
      entry.locator("[aria-hidden=true]").first(),
      ...(await entry.locator("dd").all()),
      entry.getByText(/Reaches the limit about/),
    ]
    return Promise.all(cells.map(async (cell) => (await cell.boundingBox())!))
  }
  if (page.viewportSize()!.width >= 1150) {
    const wideRows = async () => {
      for (const drive of ["soon", "offline", "later"]) {
        expect((await row(drive).boundingBox())!.height, drive).toBeLessThanOrEqual(32)
      }
      const starts = (await boxes("soon")).map(({ x }) => x)
      expect(starts).toEqual([...new Set(starts)].sort((a, b) => a - b))
      expect((await boxes("later")).map(({ x }) => x)).toEqual(starts)
      await expect(drives.locator("[aria-hidden=true]").getByText("Free", { exact: true })).toBeVisible()
    }
    await wideRows()
    await page.setViewportSize({ width: 1150, height: 900 })
    await wideRows()
  } else {
    const [name, bar, used, free, size, limit, day] = await boxes("soon")
    expect(Math.abs(name!.y - day!.y)).toBeLessThanOrEqual(3)
    expect(bar!.y).toBeGreaterThan(day!.y)
    expect(used!.y).toBeGreaterThan(bar!.y)
    expect([free!.y, size!.y, limit!.y]).toEqual([used!.y, used!.y, used!.y])
    expect([used!.x, free!.x, size!.x, limit!.x]).toEqual([used!.x, free!.x, size!.x, limit!.x].sort((a, b) => a - b))
    const cap = row("soon").getByText("57.6 GiB free inside Linux, keeps 4 GiB there", { exact: true })
    expect((await cap.boundingBox())!.y).toBeGreaterThan(used!.y)
    for (const cell of await row("soon").locator("h4, dd, p").all()) {
      expect(await cell.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true)
    }
    await noSidewaysOverflow(page)
  }
})

test("root shows Windows headroom and labels unverified Linux free space", async ({ app, page }) => {
  const disk = { used_gb: 249.1, free_gb: 750.9, total_gb: 1000, limit_gb: 70 }
  app.files["agents.json"] = { hosts: [
    { host: "tower-1", readable: true, disks: [
      { name: "/", ...disk, backing_drive: "D:", usable_free_gb: 56 },
      { name: "/mnt/image", ...disk, backing_unknown: true },
    ] },
  ] }
  await app.open("#/telemetry")
  const drives = page.getByRole("region", { name: "Drives", exact: true })
  const row = (name: string) => drives.getByRole("listitem").filter({ has: page.getByRole("heading", { name, exact: true }) })
  const root = row("/")
  const free = root.locator("dd").nth(1)
  await expect(free).toContainText("56 GiB")
  await expect(free).toContainText("on Windows drive D:")
  await expect(free).not.toContainText("750.9")
  await expect(root.getByText("750.9 GiB free inside Linux, keeps 70 GiB there", { exact: true })).toBeVisible()
  const unknown = row("/mnt/image")
  const unknownFree = unknown.locator("dd").nth(1)
  await expect(unknownFree).toContainText("free inside Linux, Windows drive not known")
  const guest = unknownFree.getByText("750.9 GiB", { exact: true })
  expect(await guest.evaluate((el) => parseFloat(getComputedStyle(el).fontSize))).toBeLessThan(
    await free.getByText("56 GiB", { exact: true }).evaluate((el) => parseFloat(getComputedStyle(el).fontSize)),
  )
  await noSidewaysOverflow(page)
})

test("WSL reserves share the Free basis in Drives and the guest basis in Disk used", async ({ app, page }) => {
  const stamp = "2026-12-25T00:00:00Z"
  const today = 1798156800
  app.files["agents.json"] = { generated_at: stamp, hosts: [
    { host: "tower-1", readable: true, disks: [
      { name: "/", used_gb: 267.5, free_gb: 732.5, total_gb: 1000, limit_gb: 708, backing_drive: "D:", usable_free_gb: 42 },
      { name: "/mnt/image", used_gb: 107.4, free_gb: 292.6, total_gb: 400, limit_gb: 276, backing_drive: "G:", usable_free_gb: 57.6 },
      { name: "/mnt/equal", used_gb: 84, free_gb: 16, total_gb: 100, limit_gb: 8, backing_drive: "D:", usable_free_gb: 16 },
      { name: "/mnt/unknown", used_gb: 20, free_gb: 80, total_gb: 100, limit_gb: 60, backing_unknown: true },
      { name: "/mnt/clamped", used_gb: 50, free_gb: 50, total_gb: 100, limit_gb: 5, backing_drive: "D:", usable_free_gb: 12 },
      { name: "/mnt/reached", used_gb: 50, free_gb: 50, total_gb: 100, limit_gb: 50, backing_drive: "D:", usable_free_gb: 12 },
    ] },
  ] }
  app.files["telemetry.json"] = { today, generated_at: today, charts: [
    { id: "disk", title: "Disk used", unit: "GiB", source: "Fixture", through: today,
      series: [{ computer: "tower-1", label: "Disk 1", values: [
        { at: today - 86400, value: 260, samples: 1 }, { at: today, value: 267.5, samples: 1 },
      ] }] },
  ], drive_forecasts: { inventory_at: stamp, hosts: [
    { host: "tower-1", disks: [{ index: 0, status: "date", at: today + 5 * 86400 }] },
  ] } }
  await page.clock.setFixedTime(new Date(stamp))
  await app.open("#/telemetry")
  const drives = page.getByRole("region", { name: "Drives", exact: true })
  const row = (name: string) => drives.getByRole("listitem").filter({ has: page.getByRole("heading", { name, exact: true }) })
  const keep = (name: string) => row(name).locator("dl > div").filter({ has: page.getByRole("term").filter({ hasText: "Keep free" }) }).locator("dd")
  const mark = (name: string) => row(name).locator(".border-dashed")
  await expect(keep("/")).toHaveText("17.5 GiB")
  await expect(keep("/mnt/image")).toHaveText("41 GiB")
  await expect(keep("/mnt/equal")).toHaveText("8 GiB")
  await expect(keep("/mnt/unknown")).toHaveText("60 GiB inside Linux")
  await expect(keep("/mnt/clamped")).toHaveText("0 GiB")
  await expect(mark("/mnt/clamped")).toHaveCount(0)
  await expect(mark("/")).toHaveAttribute("style", /98\.25%/)
  await expect(row("/").getByText("732.5 GiB free inside Linux, keeps 708 GiB there", { exact: true })).toBeVisible()
  await expect(row("/mnt/image").getByText("292.6 GiB free inside Linux, keeps 276 GiB there", { exact: true })).toBeVisible()
  await expect(row("/mnt/reached").getByText("Keep-free mark reached", { exact: true })).toBeVisible()
  await expect(row("/").getByText("Reaches the limit about 30 December", { exact: true })).toBeVisible()
  const chart = page.getByRole("region", { name: "Disk used", exact: true })
  const plot = chart.getByRole("img", { name: /^Disk used/ })
  await plot.press("End")
  await expect(chart.getByText(/\/ 27 %/)).toBeVisible()
  await chart.getByLabel("About Disk used").press("Enter")
  await expect(chart.getByText("Inside Linux · Free 732.5 GiB · Keep free 708 GiB")).toBeVisible()
  await noSidewaysOverflow(page)
})
