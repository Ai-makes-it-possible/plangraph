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
  expect(driveLayout(guest!)).toEqual({ used: 40, free: 50, mark: 95 })
  expect(guest).toMatchObject({ freeGb: 50, backingDrive: "E:", usableFreeGb: 12 })
  expect(old!.limitGb).toBeNull()
  const series = { computer: "tower-1", label: "Disk 2", project: null, model: null, values: [] }
  expect(diskDetails(agents, undefined, series)).toMatchObject({ freeGb: 8, limitGb: 10 })
  const data = readTelemetry({ today: 0, charts: [], drive_forecasts: { inventory_at: "fixture", hosts: [
    { host: "tower-1", disks: [{ index: 1, status: "reached" }, { index: 2, status: "date", at: 172800 }] },
  ] } })
  expect(driveForecastText(low!, data.driveForecasts?.hosts[0]?.disks[0])).toBe("limit reached")
  expect(driveForecastText(guest!, data.driveForecasts?.hosts[0]?.disks[1])).toBe("Estimated limit date 1970-01-03 UTC")
  expect(driveForecastText(old!)).toBeNull()
})
