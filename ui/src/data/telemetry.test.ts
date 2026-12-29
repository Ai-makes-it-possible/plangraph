import { describe, expect, it } from "vitest"
import { chartRows, DAY, HOUR, readTelemetry, telemetryCsv } from "./telemetry"

const today = 30 * DAY
const all = { project: "", computer: "", model: "" }

describe("telemetry presentation", () => {
  it.each(["merged", "merge_time", "items", "duration", "rounds", "ci", "tokens", "cpu", "memory", "disk", "writers"])(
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

  it("gives an hourly chart one row per computer and hour, up to its newest observation", () => {
    const writers = readTelemetry({ today, charts: [{
      id: "writers", title: "Writers at work", unit: "writers", source: "fixture", average: true,
      step: HOUR, through: today + 2 * HOUR + 600, reason: "Agent readings: last record of 1970-01-31.",
      series: [{ computer: "Fixture node", values: [{ at: today, value: 1.5, samples: 2 }, { at: today + 2 * HOUR, value: 0, samples: 1 }] }],
    }] }).charts[0]!
    expect(writers.reason).toBe("Agent readings: last record of 1970-01-31.")
    const rows = chartRows(writers, all, today, today)
    expect(rows.map(({ label, value }) => [label, value])).toEqual([["Fixture node", 1.5], ["Fixture node", null], ["Fixture node", 0]])
    expect(telemetryCsv(rows, writers.step)).toBe(
      "hour_utc,end_utc_exclusive,series,value,observations\r\n"
      + '1970-01-31 00:00,,"Fixture node",1.5,2\r\n'
      + '1970-01-31 01:00,,"Fixture node",,\r\n'
      + '1970-01-31 02:00,,"Fixture node",0,1\r\n',
    )
    // A long span starts no earlier than the week the hourly values cover.
    expect(chartRows(writers, all, today - 29 * DAY, today)).toHaveLength(7 * 24 + 1)
    expect(chartRows({ ...writers, through: null, series: [] }, all, today, today)).toEqual([])
  })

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

it.each([HOUR, DAY])("exports only rows whose starts are inside the half-open range (%s)", (step) => {
  const rows = [0, 1, 2, 3].map((i) => ({ at: today + i * step, until: null, label: "Sample", value: i, samples: 1 }))
  const csv = telemetryCsv(rows, step, { from: today + step, to: today + 3 * step })
  expect(csv.trim().split("\r\n").slice(1).map((line) => line.split(",").at(-2))).toEqual(["1", "2"])
})

it("labels exported storage values as GiB and preserves their recorded amounts", () => {
  const rows = [{ at: today, until: null, label: "Sample", value: 2010, samples: 1 }]
  expect(telemetryCsv(rows, DAY, undefined, "GiB")).toBe(
    'day_utc,end_utc_exclusive,series,value_gib,observations\r\n1970-01-31,,"Sample",2010,1\r\n',
  )
})
