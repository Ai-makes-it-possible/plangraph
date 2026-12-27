import { expect, test } from "vitest"
import { DAY, HOUR, readTelemetry } from "@/data/telemetry"
import { ALL_FILTERS, pageRange, publishedRange, telemetryAxis, telemetryView, type TelemetryGroup } from "./telemetryView"

test("the plot stops at publication or the selected end, whichever came first", () => {
  const publication = 16 * 3600 + 10 * 60
  for (const days of [7, 30]) {
    expect(telemetryAxis({ from: -(days - 1) * DAY, to: DAY }, 3600, publication, 0))
      .toEqual({ from: 0, to: publication, shortened: true })
  }
  expect(telemetryAxis({ from: 0, to: 3600 }, 3600, publication, 0).to).toBe(3600)
})

const today = 100 * DAY
const points = [{ at: today - DAY, value: 7, samples: 1, until: null }, { at: today, value: 8, samples: 1, until: null }]
const { charts } = readTelemetry({ today, charts: [
  { id: "cpu", title: "Processor", unit: "cores", source: "fixture", series: [
    { computer: "Maple", project: "paper", model: "draft", values: points },
    { computer: "Alder", project: "ink", model: "press", values: points },
    { computer: "Hazel", values: points },
  ] },
  { id: "disk", title: "Disks", unit: "GB", source: "fixture", step: HOUR, through: today, series: [
    { computer: "Alder", label: "First disk", values: points },
    { computer: "Alder", label: "Second disk", values: points },
  ] },
  { id: "writers", title: "Writers", unit: "agents", source: "fixture", series: [{ values: points }] },
  { id: "items", title: "Items done", unit: "items", source: "fixture", reason: "Source missing.", series: [] },
] })

test("each series belongs to exactly one card in any grouping", () => {
  const range = pageRange(charts, today, "7")
  for (const grouping of ["kind", "computer", "project"] as TelemetryGroup[]) {
    const view = telemetryView(charts, ALL_FILTERS, grouping, range, today)
    expect(view.sections.flatMap(([, cards]) => cards.flatMap(({ chart, tracks }) =>
      tracks.map(({ id }) => `${chart.id}-${id}`))).sort()).toEqual(["cpu-0", "cpu-1", "cpu-2", "disk-0", "disk-1", "writers-0"])
    if (grouping !== "kind") expect(view.sections.at(-1)?.[0]).toBe("")
    expect(view.empty).toMatchObject([{ reason: "Source missing." }])
  }
})

test("filters preserve colour positions and identify unsupported dimensions", () => {
  const range = pageRange(charts, today, "7")
  const first = telemetryView(charts, ALL_FILTERS, "kind", range, today).sections[0]![1][0]!.tracks[0]!
  const view = telemetryView(charts, { ...ALL_FILTERS, computer: "Maple", model: "draft" }, "kind", range, today)
  expect(view.sections[0]?.[1][0]?.tracks.map(({ label, colour }) => [label, colour])).toEqual([[first.label, first.colour]])
  expect(view.empty.find(({ chart }) => chart.id === "disk")?.reason).toMatch(/No model breakdown/)
})

test("published and selected ranges bound daily and hourly data independently", () => {
  expect(publishedRange(charts[0]!, today)).toEqual({ from: today - 29 * DAY, to: today + DAY })
  expect(publishedRange(charts[1]!, today)).toEqual({ from: today - 7 * DAY + HOUR, to: today + HOUR })
  const view = telemetryView(charts, ALL_FILTERS, "kind", { from: today, to: today + HOUR }, today)
  expect(view.sections[0]?.[1][0]?.tracks[0]?.rows.map(({ value }) => value)).toEqual([8])
})

test("project ink is independent of grouping and unnamed merges use the neutral track", () => {
  const chart = { ...charts[0]!, id: "merged", title: "Merged pull requests", series: [
    { project: "paper", computer: null, model: null, label: null, values: points },
    { project: null, computer: null, model: null, label: "Merged pull requests", values: points },
  ] }
  for (const grouping of ["kind", "computer", "project"] as const) {
    const { sections } = telemetryView([chart], ALL_FILTERS, grouping, pageRange([chart], today, "7"), today, new Map([["paper", 5]]))
    const tracks = sections.flatMap(([, cards]) => cards.flatMap(({ tracks }) => tracks))
    expect(tracks).toMatchObject([
      { label: "paper", colour: { project: 5 } },
      { label: "project not known", colour: { kind: "neutral" } },
    ])
  }
})

test("an intraday own range excludes daily readings beginning before the selected time", () => {
  const range = { from: today + HOUR, to: today + 2 * HOUR }
  const view = telemetryView([charts[0]!], ALL_FILTERS, "kind", range, today)
  expect(view.sections).toEqual([])
  expect(view.empty).toHaveLength(1)
})
