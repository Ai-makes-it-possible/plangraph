import { expect, test } from "vitest"
import { DAY, HOUR, readTelemetry, type Chart } from "@/data/telemetry"
import { ALL_FILTERS, pageRange, publishedRange, telemetryAxis, telemetryView, type TelemetryGroup } from "./telemetryView"
import { readResourceHistory } from "@/data/resourceHistory"
import { resourceCharts } from "./telemetryResources"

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
  { id: "disk", title: "Disks", unit: "GiB", source: "fixture", step: HOUR, through: today, series: [
    { computer: "Alder", label: "First disk", values: points },
    { computer: "Alder", label: "Second disk", values: points },
  ] },
  { id: "writers", title: "Writers", unit: "agents", source: "fixture", series: [{ values: points }] },
  { id: "items", title: "Items done", unit: "items", source: "fixture", reason: "Source missing.", series: [] },
] })

test("each series belongs to exactly one card in any grouping", () => {
  const range = pageRange(charts, today, "7")
  const expected = charts.flatMap(({ id, series }) => series.map(({ computer, project, model, label }) =>
    `${id}-${JSON.stringify([computer, project, model, label])}`)).sort()
  for (const grouping of ["kind", "computer", "project"] as TelemetryGroup[]) {
    const view = telemetryView(charts, ALL_FILTERS, grouping, range, today)
    expect(view.sections.flatMap(([, cards]) => cards.flatMap(({ chart, tracks }) =>
      tracks.map(({ id }) => `${chart.id}-${id}`))).sort()).toEqual(expected)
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

test("model-only tracks keep their palette position through filtering", () => {
  const models = ["a", "b", "c", "d", "e", "f", "g", "b"]
  const chart: Chart = { ...charts[0]!, id: "tokens", series: models.map((model, i) => ({
    model, label: String(i), project: null, computer: null, values: points,
  })) }
  const tracks = (model: string) => telemetryView([chart], { ...ALL_FILTERS, model }, "kind",
    pageRange([chart], today, "7"), today).sections[0]![1][0]!.tracks
  const colours = tracks("").map(({ colour }) => colour)
  expect(new Set(colours.slice(0, 6).map(({ computer }) => computer)).size).toBe(6)
  expect(colours.slice(0, 6).every(({ dash }) => dash === undefined)).toBe(true)
  expect(colours[6]).toEqual({ ...colours[0], dash: "5 3" })
  expect(colours[7]).toEqual({ ...colours[1], dash: "5 3" })
  expect(tracks("b").map(({ colour }) => colour)).toEqual([colours[1], colours[7]])
})

test("mixed tracks share one palette and retain their styles through filtering", () => {
  const chart: Chart = { ...charts[0]!, id: "tokens", series: [
    { project: "paper", computer: "Maple", model: "draft" },
    { project: null, computer: "Maple", model: null },
    { project: null, computer: null, model: "draft" },
    { project: null, computer: null, model: null },
    { project: null, computer: null, model: "draft" },
    { project: "ink", computer: null, model: null },
  ].map((series, i) => ({ ...series, label: String(i), values: points })) }
  const tracks = (model: string) => telemetryView([chart], { ...ALL_FILTERS, model }, "kind",
    pageRange([chart], today, "7"), today).sections[0]![1][0]!.tracks
  const all = tracks("")
  expect(new Set(all.map(({ colour }) => colour.computer)).size).toBe(6)
  expect(all.every(({ colour }) => !colour.dash)).toBe(true)
  expect(tracks("draft").map(({ colour }) => colour)).toEqual([all[0]!.colour, all[2]!.colour, all[4]!.colour])
})

test("the first 24 track styles differ and the 25th repeats the first", () => {
  const chart: Chart = { ...charts[0]!, series: Array.from({ length: 25 }, (_, i) => ({
    project: null, computer: null, model: "draft", label: String(i), values: points,
  })) }
  const tracks = telemetryView([chart], ALL_FILTERS, "kind", pageRange([chart], today, "7"), today)
    .sections[0]![1][0]!.tracks
  expect(new Set(tracks.slice(0, 24).map(({ colour }) => JSON.stringify(colour))).size).toBe(24)
  expect(tracks[24]?.colour).toEqual(tracks[0]?.colour)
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
  const tracks = (grouping: TelemetryGroup) => telemetryView([chart], ALL_FILTERS, grouping, pageRange([chart], today, "7"), today)
    .sections.flatMap(([, cards]) => cards.flatMap(({ tracks }) => tracks))
    .map(({ label, colour }) => ({ label, colour }))
  expect(tracks("kind")).toEqual([
    { label: "paper", colour: { computer: 0, dash: undefined } },
    { label: "project not known", colour: { computer: 1, dash: undefined } },
  ])
  expect(tracks("computer")).toEqual(tracks("kind"))
  expect(tracks("project")).toEqual(tracks("kind"))
})

test("an intraday own range excludes daily readings beginning before the selected time", () => {
  const range = { from: today + HOUR, to: today + 2 * HOUR }
  const view = telemetryView([charts[0]!], ALL_FILTERS, "kind", range, today)
  expect(view.sections).toEqual([])
  expect(view.empty).toHaveLength(1)
})

const history = readResourceHistory({ start: today, step: 300, hosts: [
  { index: 0, host: "Alder", cpu: [5, 6], memory: [], disks: [{ index: 1, values: [10, 12] }, { index: 0, values: [7, 8] }] },
] })
const dayRange = { from: today, to: today + DAY }

test.each([
  ["stale", "Agent readings: last record of 1970-04-10."],
  ["missing", "Agent readings: source not set."],
  ["unreadable", "Agent readings: source unreadable."],
  ["fresh", null],
])("five-minute resource charts retain the %s publisher reason", (_, reason) => {
  const resource = { ...charts[0]!, reason }
  expect(resourceCharts([resource], history, dayRange, true)[0]).toMatchObject({ step: 300, reason })
})

test("series keys follow the same disks across daily and reordered five-minute data", () => {
  const daily = { ...charts[1]!, step: DAY, series: charts[1]!.series.map((series, i) => ({
    ...series, label: `Alder · Disk ${i + 1}`,
  })) }
  const fine = resourceCharts([daily], history, dayRange, true)[0]!
  const tracks = (chart: Chart) =>
    telemetryView([chart], ALL_FILTERS, "kind", dayRange, today).sections[0]![1][0]!.tracks
  const coarse = tracks(daily)
  const detailed = tracks(fine)
  expect(detailed.map(({ label }) => label)).toEqual(coarse.map(({ label }) => label).reverse())
  expect(detailed.find(({ label }) => label === "Disk 1")?.id).toBe(coarse.find(({ label }) => label === "Disk 1")?.id)
  expect(detailed[0]?.id).not.toBe(detailed[1]?.id)
})

test.each(["duration", "rounds"])("%s distinguishes two computers and two models in the same project", (id) => {
  const chart: Chart = { ...charts[0]!, id, series: ["Maple", "Alder"].flatMap((computer) =>
    ["draft", "press"].map((model) => ({ project: "paper", computer, model, label: null, values: points }))) }
  const tracks = (grouping: TelemetryGroup, computer = "", model = "") =>
    telemetryView([chart], { ...ALL_FILTERS, computer, model }, grouping, pageRange([chart], today, "7"), today)
      .sections.flatMap(([, cards]) => cards.flatMap(({ tracks }) => tracks))
  const all = tracks("kind")
  expect(new Set(all.map(({ colour }) => colour.computer)).size).toBe(4)
  expect(all.every(({ colour }) => !colour.dash && colour.kind === undefined)).toBe(true)
  for (const grouping of ["kind", "computer", "project"] as const) {
    expect(tracks(grouping, "Maple", "press")[0]?.colour).toEqual(all[1]?.colour)
  }
})
