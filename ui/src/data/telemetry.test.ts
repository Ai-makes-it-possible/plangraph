import { describe, expect, it } from "vitest"
import { chartRows, DAY, readTelemetry, telemetryCsv } from "./telemetry"

const today = 30 * DAY
const all = { project: "", computer: "", model: "" }

describe("telemetry presentation", () => {
  it.each(["merged", "items", "duration", "rounds", "ci", "tokens", "cpu", "memory", "disk"])(
    "keeps data, gaps and an empty %s chart distinct in the table and CSV",
    (id) => {
      const chart = readTelemetry({ today, charts: [{
        id, title: id, unit: "count", source: "fixture",
        series: [{ model: "model-one", values: [{ at: today - 2 * DAY, value: 0, samples: 1 }, { at: today, value: 4, samples: 2 }] }],
      }] }).charts[0]!
      const rows = chartRows(chart, all, today - 2 * DAY, today)
      expect(rows.map(({ value }) => value)).toEqual([0, null, 4])
      expect(telemetryCsv(rows)).toContain(',,"",,\r\n')
      expect(telemetryCsv(rows)).toContain(',,"",0,1\r\n')
      expect(chartRows(chart, { ...all, model: "other" }, today, today)[0]?.value).toBeNull()
      expect(chartRows({ ...chart, series: [] }, all, today, today)[0]?.value).toBeNull()
    },
  )

  it("preserves the whole CI week when it overlaps a multi-day span", () => {
    const ci = readTelemetry({ today, charts: [{
      id: "ci", title: "CI minutes", unit: "minutes", source: "fixture",
      series: [{ values: [{ at: today - 8 * DAY, until: today - DAY, value: 19, samples: 1 }] }],
    }] }).charts[0]!
    const weekly = chartRows(ci, all, today - 6 * DAY, today)
    expect(weekly[0]).toMatchObject({ at: today - 8 * DAY, until: today - DAY, value: 19 })
    expect(weekly.slice(1).map(({ value }) => value)).toEqual([null, null])
    expect(chartRows(ci, all, today, today)[0]?.value).toBeNull()
  })
})
