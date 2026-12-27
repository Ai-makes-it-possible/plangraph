import { chartRows, DAY, DIMENSIONS, HOUR, options, type Chart, type Filters, type Series, type TelemetryRange, type TrendRow } from "@/data/telemetry"
import { computerColours, diskColour, type MetricColour } from "./metricColours"

export type TelemetryGroup = "kind" | "computer" | "project"
export const FILTER_NAMES = { project: "Project", computer: "Computer", model: "Model" }
export const ALL_FILTERS: Filters = { project: "", computer: "", model: "" }
export const SPANS = [["1", "24 h"], ["7", "7 days"], ["30", "30 days"], ["own", "Own"]] as const

export interface Track {
  id: number
  label: string
  computer: string | null
  colour: MetricColour
  rows: TrendRow[]
}

export interface Measurement {
  chart: Chart
  tracks: Track[]
}

const timestamp = (row: number) => new Date(row * 1000).toISOString()

/** Use UTC calendar components in the native local date and time input. */
export const utcInput = (seconds: number) => timestamp(seconds).slice(0, 16)

/** Interpret the native input as UTC regardless of the reader's time zone. */
export const fromUtcInput = (value: string) => Date.parse(`${value}Z`) / 1000

/** Retention includes the last bin, whose end is the upper bound for exports. */
export function publishedRange(chart: Chart, today: number): TelemetryRange {
  const last = chart.step === DAY ? today
    : Math.min(today + DAY - HOUR, Math.floor((chart.through ?? today) / HOUR) * HOUR)
  const to = last + chart.step
  return { from: to - (chart.step === DAY ? 30 : 7) * DAY, to }
}

/** Bound the page to the publication while retaining the reader's own dates in the address. */
export function pageRange(charts: Chart[], today: number, span: string, start?: string, end?: string): TelemetryRange {
  const hours = charts.filter((chart) => chart.step === HOUR && chart.through !== null)
  const latest = Math.max(today + HOUR, ...hours.map((chart) => publishedRange(chart, today).to))
  const to = span === "1" && hours.length ? latest : today + DAY
  if (span !== "own") return { from: to - Number(span) * DAY, to }
  return {
    from: start === undefined ? to - 7 * DAY : fromUtcInput(start),
    to: end === undefined ? to : fromUtcInput(end),
  }
}

/** Keep the original series dimensions in the legend and export. */
function seriesName(series: Series, title: string) {
  return [...new Set([series.label, series.computer, series.project, series.model].filter(Boolean))].join(" · ") || title
}

/** Use one row builder for chart history and export, with a bounded aligned step. */
export function trackRows(chart: Chart, series: Series, label: string, bounds: TelemetryRange, today: number) {
  const start = Math.floor(bounds.from / chart.step) * chart.step
  return chartRows({ ...chart, series: [{ ...series, label }] }, ALL_FILTERS, start, today)
    .filter(({ at, until }) => at < bounds.to && (at >= bounds.from || (until ?? 0) > bounds.from))
}

/** Place every matching original series in one card under the selected grouping. */
export function telemetryView(charts: Chart[], filters: Filters, grouping: TelemetryGroup, range: TelemetryRange, today: number) {
  const computers = computerColours(options(charts, "computer"))
  const sections = new Map<string, Measurement[]>()
  const empty: { chart: Chart; reason: string }[] = []
  for (const chart of charts) {
    const unsupported = DIMENSIONS.filter((key) => filters[key] && !chart.series.some((series) => series[key] !== null))
    const bounds = publishedRange(chart, today)
    const within = { from: Math.max(bounds.from, range.from), to: Math.min(bounds.to, range.to) }
    const cards = new Map<string, Track[]>()
    const diskSlots = new Map<string | null, number>()
    chart.series.forEach((series, id) => {
      const slot = diskSlots.get(series.computer) ?? 0
      diskSlots.set(series.computer, slot + 1)
      if (unsupported.length || !(within.from < within.to) || !DIMENSIONS.every((key) => !filters[key] || series[key] === filters[key])) return
      const label = seriesName(series, chart.title)
      const rows = trackRows(chart, series, label, within, today)
      if (!rows.some(({ value }) => value !== null)) return
      const colour = chart.id === "disk" ? diskColour(slot)
        : grouping === "kind" && series.computer ? computers.get(series.computer) ?? { kind: chart.id }
        : { kind: chart.id }
      const section = grouping === "kind" ? "" : series[grouping] ?? ""
      const tracks = cards.get(section) ?? []
      if (!cards.has(section)) cards.set(section, tracks)
      tracks.push({ id, label, computer: series.computer, colour, rows })
    })
    if (!cards.size) {
      const explanation = unsupported.length
        ? `No ${unsupported.map((key) => FILTER_NAMES[key].toLowerCase()).join(", ")} breakdown for this source.`
        : null
      empty.push({ chart, reason: [explanation, chart.reason ?? `No data in this span. ${chart.missing}`].filter(Boolean).join(" ") })
    }
    for (const [section, tracks] of cards) {
      const entries = sections.get(section) ?? []
      if (!sections.has(section)) sections.set(section, entries)
      entries.push({ chart, tracks })
    }
  }
  return { sections: [...sections].sort(([a], [b]) => a && b ? a.localeCompare(b) : a ? -1 : b ? 1 : 0), empty }
}
