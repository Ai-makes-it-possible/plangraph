import { expect, test } from "vitest"
import { readAgents } from "@/data/agents"
import { readTelemetry } from "@/data/telemetry"
import { diskDetails, driveForecastText, driveLayout, driveReserve } from "./telemetryResources"

test("drive presentation distinguishes a missing reading, a reserve, and Windows headroom", () => {
  const agents = readAgents({ hosts: [{ host: "tower-1", disks: [
    { name: "missing", reason: "timeout" },
    { name: "low", used_gb: 92, free_gb: 8, total_gb: 100, limit_gb: 10 },
    { name: "guest", used_gb: 40, free_gb: 50, total_gb: 100, limit_gb: 5, backing_drive: "E:", usable_free_gb: 12 },
    { name: "old", used_gb: 1, free_gb: 8, total_gb: 9 },
  ] }] })
  const [missing, low, guest, old] = agents.hosts[0]!.disks!
  expect(driveLayout(missing!)).toBeNull()
  expect(driveLayout(low!)).toEqual({ used: 92, free: 8, mark: 90 })
  expect(driveLayout(guest!)).toEqual({ used: 40, free: 12, mark: null })
  expect(guest).toMatchObject({ freeGb: 50, backingDrive: "E:", usableFreeGb: 12 })
  expect(old!.limitGb).toBeNull()
  const series = { computer: "tower-1", label: "Disk 2", project: null, model: null, values: [] }
  expect(diskDetails(agents, undefined, series)).toMatchObject({ freeGb: 8, limitGb: 10 })
  expect(diskDetails(agents, undefined, { ...series, label: "Disk 3" })).toMatchObject({ freeGb: 50, limitGb: 5, insideLinux: true })
  const unknown = { ...guest!, backingDrive: null, usableFreeGb: null, backingUnknown: true }
  expect(driveLayout(unknown)).toEqual({ used: 40, free: 0, mark: 95 })
  const data = readTelemetry({ today: 0, charts: [], drive_forecasts: { inventory_at: "fixture", hosts: [
    { host: "tower-1", disks: [{ index: 1, status: "reached" }, { index: 2, status: "date", at: 172800 }] },
  ] } })
  expect(driveForecastText(low!, data.driveForecasts?.hosts[0]?.disks[0])).toBe("Keep-free mark reached")
  expect(driveForecastText(guest!, data.driveForecasts?.hosts[0]?.disks[1])).toBe("Reaches the limit about 3 January")
  expect(driveForecastText(old!)).toBeNull()
})

test("WSL reserves use the Free basis while keeping the guest headroom and forecast date", () => {
  const [root, image, equal, unknown, clamped, native] = readAgents({ hosts: [{ host: "tower-1", disks: [
    { name: "/", used_gb: 267.5, free_gb: 732.5, total_gb: 1000, limit_gb: 708, backing_drive: "D:", usable_free_gb: 42 },
    { name: "/mnt/image", free_gb: 292.6, limit_gb: 276, backing_drive: "G:", usable_free_gb: 57.6 },
    { name: "/mnt/equal", free_gb: 16, limit_gb: 8, backing_drive: "D:", usable_free_gb: 16 },
    { name: "/mnt/unknown", free_gb: 80, limit_gb: 60, backing_unknown: true },
    { name: "/mnt/clamped", used_gb: 40, free_gb: 50, total_gb: 100, limit_gb: 5, backing_drive: "D:", usable_free_gb: 12 },
    { name: "native", free_gb: 17, limit_gb: 4 },
  ] }] }).hosts[0]!.disks!
  expect(driveReserve(root!)).toBe(17.5)
  expect(driveReserve(image!)).toBeCloseTo(41)
  expect(driveReserve(equal!)).toBe(8)
  expect(driveReserve(unknown!)).toBe(60)
  expect(driveReserve(clamped!)).toBe(0)
  expect(driveReserve({ ...clamped!, freeGb: 100.1, limitGb: 100, usableFreeGb: 0.1 })).toBe(0)
  expect(driveReserve(native!)).toBe(4)
  expect(driveLayout(root!)?.mark).toBeCloseTo(98.25)
  expect(driveLayout(clamped!)?.mark).toBeNull()
  expect(driveForecastText({ ...clamped!, limitGb: 50 })).toBe("Keep-free mark reached")
  expect(driveForecastText({ ...clamped!, usableFreeGb: 0 })).toBe("Full")
  expect(driveForecastText(clamped!, { index: 4, status: "reached", at: null, full: false }))
    .toBe("Keep-free mark reached on Windows drive D:")
  expect(root!.limitGb).toBe(708)
  expect(root!.usableFreeGb! - driveReserve(root!)!).toBe(root!.freeGb! - root!.limitGb!)
  expect(driveForecastText(root!, { index: 0, status: "date", at: 172800, full: false })).toBe("Reaches the limit about 3 January")
})

test("full-capacity forecasts give the limiting outcome its own wording", () => {
  const [drive, guest] = readAgents({ hosts: [{ host: "tower-1", disks: [
    { name: "E:", free_gb: 39 },
    { name: "/guest", free_gb: 50, limit_gb: 10, backing_drive: "E:", usable_free_gb: 39 },
  ] }] }).hosts[0]!.disks!
  const { driveForecasts } = readTelemetry({ today: 0, charts: [], drive_forecasts: { inventory_at: "fixture", hosts: [
    { host: "tower-1", disks: [
      { index: 0, status: "date", at: 172800, full: true },
      { index: 1, status: "reached", full: true },
      { index: 2, status: "beyond_year", full: true },
      { index: 3, status: "not_filling", full: true },
    ] },
  ] } })
  const [date, reached, beyond, flat] = driveForecasts!.hosts[0]!.disks
  expect(driveForecastText(drive!, date)).toBe("Full on about 3 January")
  expect(driveForecastText(guest!, date)).toBe("Full on about 3 January")
  expect(driveForecastText({ ...drive!, freeGb: 0 }, reached)).toBe("Full")
  expect(driveForecastText(drive!, beyond)).toBe("Full in more than a year")
  expect(driveForecastText(drive!, flat)).toBe("Not filling")
  expect(driveForecastText({ ...drive!, backingUnknown: true })).toBe("Space on its Windows drive not known")
})

test("a drive the profile keeps out of use carries its reason", () => {
  const agents = readAgents({ hosts: [{ host: "tower-1", disks: [
    { name: "/mnt/scratch", used_gb: 10, free_gb: 80, total_gb: 100, not_used: "failing disk" },
    { name: "/mnt/work", used_gb: 10, free_gb: 80, total_gb: 100 },
  ] }] })
  const [scratch, work] = agents.hosts[0]!.disks!
  expect(scratch!.notUsed).toBe("failing disk")
  expect(work!.notUsed).toBeNull()
})
