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
    await expect(drives.getByText("no limit set", { exact: true }).first()).toBeVisible()
    await expect(drives.getByText("limit reached", { exact: true })).toBeVisible()
    await expect(drives.getByText("12 GiB usable with Windows drive E:", { exact: true })).toBeVisible()
    await expect(drives.getByText("Estimated limit date 2026-12-27 UTC", { exact: true })).toBeVisible()
    await expect(drives.getByRole("heading", { name: "coding-vm" }).locator("..")).toContainText(/No result came in time/i)
    expect(await drives.evaluate((a, b) => !!(a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING), await chart.elementHandle())).toBe(true)
    await chart.getByLabel("About Disk used").press("Enter")
    await expect(chart.getByText("Free 8 GiB · Limit 10 GiB")).toBeVisible()
    await chart.getByLabel("About Disk used").press("Enter")
    await noSidewaysOverflow(page)
  }
})
