import { expect, test } from "vitest"
import { readAgents } from "@/data/agents"
import { readTelemetry } from "@/data/telemetry"
import { diskDetails, driveForecastText, driveLayout } from "./telemetryResources"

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
  expect(driveLayout(guest!)).toEqual({ used: 40, free: 12, mark: 95 })
  expect(guest).toMatchObject({ freeGb: 50, backingDrive: "E:", usableFreeGb: 12 })
  expect(old!.limitGb).toBeNull()
  const series = { computer: "tower-1", label: "Disk 2", project: null, model: null, values: [] }
  expect(diskDetails(agents, undefined, series)).toMatchObject({ freeGb: 8, limitGb: 10 })
  expect(diskDetails(agents, undefined, { ...series, label: "Disk 3" })).toMatchObject({ freeGb: 12, limitGb: 5 })
  const unknown = { ...guest!, backingDrive: null, usableFreeGb: null, backingUnknown: true }
  expect(driveLayout(unknown)).toEqual({ used: 40, free: 0, mark: 95 })
  const data = readTelemetry({ today: 0, charts: [], drive_forecasts: { inventory_at: "fixture", hosts: [
    { host: "tower-1", disks: [{ index: 1, status: "reached" }, { index: 2, status: "date", at: 172800 }] },
  ] } })
  expect(driveForecastText(low!, data.driveForecasts?.hosts[0]?.disks[0])).toBe("Keep-free mark reached")
  expect(driveForecastText(guest!, data.driveForecasts?.hosts[0]?.disks[1])).toBe("Reaches it on about 1970-01-03")
  expect(driveForecastText(old!)).toBeNull()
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
  expect(driveForecastText(drive!, date)).toBe("Full on about 1970-01-03")
  expect(driveForecastText(guest!, date)).toBe("Full on about 1970-01-03")
  expect(driveForecastText({ ...drive!, freeGb: 0 }, reached)).toBe("Full")
  expect(driveForecastText(drive!, beyond)).toBe("Full in more than a year")
  expect(driveForecastText(drive!, flat)).toBe("Not filling")
  expect(driveForecastText({ ...drive!, backingUnknown: true })).toBe("Space on its Windows drive not known")
})
