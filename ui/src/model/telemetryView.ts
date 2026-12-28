import { chartRows, DAY, DIMENSIONS, HOUR, options, type Chart, type Filters, type Series, type TelemetryRange, type TrendRow } from "@/data/telemetry"
import { seriesColours, diskColour, type MetricColour } from "./metricColours"

export type TelemetryGroup = "kind" | "computer" | "project"
export const FILTER_NAMES = { project: "Project", computer: "Computer", model: "Model" }
export const ALL_FILTERS: Filters = { project: "", computer: "", model: "" }
export const SPANS = [["1", "24 h"], ["7", "7 days"], ["30", "30 days"], ["own", "Own"]] as const

export interface Track {
  id: string
  series: Series
  label: string
  computer: string | null
  exportLabel?: string
  capacity?: number
  colour: MetricColour
  rows: TrendRow[]
}

export interface Measurement {
  chart: Chart
  tracks: Track[]
}

/** Keep the plotted time axis within the selected range and the published data. */
export function telemetryAxis(range: TelemetryRange, step: number, publishedAt: number | null, first: number) {
  const to = Math.min(range.to, publishedAt ?? Math.ceil(range.to / step) * step - step)
  const shortened = first - range.from > (to - range.from) / 4
  return { from: shortened ? first : Math.min(first, range.from), to, shortened }
}

const timestamp = (row: number) => new Date(row * 1000).toISOString()

/** Use UTC calendar components in the native local date and time input. */
export const utcInput = (seconds: number) => timestamp(seconds).slice(0, 16)

/** Interpret the native input as UTC regardless of the reader's time zone. */
export const fromUtcInput = (value: string) => Date.parse(`${value}Z`) / 1000

/** Retention includes the last bin, whose end is the upper bound for exports. */
export function publishedRange(chart: Chart, today: number): TelemetryRange {
  if (chart.bounds) return chart.bounds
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

/** Give each component of a series label once. */
function seriesName(series: Series, chart: Chart, grouping: TelemetryGroup) {
  const label = chart.id === "merged" && !series.project ? "project not known" : series.label
  const labels = [series.computer, ...(label?.split(" · ") ?? []), series.project, series.model]
  const name = [...new Set(labels.filter(Boolean))].filter((part) =>
    part !== series.computer || (chart.id !== "disk" && grouping !== "computer")).join(" · ")
  if (name) return name
  return chart.title
}

/** Use one row builder for chart history and export, with a bounded aligned step. */
export function trackRows(chart: Chart, series: Series, label: string, bounds: TelemetryRange, today: number) {
  const start = Math.floor(bounds.from / chart.step) * chart.step
  return chartRows({ ...chart, series: [{ ...series, label }] }, ALL_FILTERS, start, today)
    .filter(({ at, until }) => at < bounds.to && (at >= bounds.from || (until ?? 0) > bounds.from))
}

/** Use the published dimensions and label as a stable track identity. */
const seriesId = ({ computer, project, model, label }: Series) => JSON.stringify([computer, project, model, label])

/** Assign palette positions to full track identities before filters and ranges hide any tracks. */
function projectTrackColours(series: Series[]) {
  const counts = new Map<string, number>()
  for (const track of series) {
    if (track.project) counts.set(track.project, (counts.get(track.project) ?? 0) + 1)
  }
  return seriesColours(series.filter(({ project, computer, model }) =>
    project && (computer || model || (counts.get(project) ?? 0) > 1)).map(seriesId))
}

/** Place every matching original series in one card under the selected grouping. */
export function telemetryView(charts: Chart[], filters: Filters, grouping: TelemetryGroup, range: TelemetryRange, today: number, projects: ReadonlyMap<string, number> = new Map(),
  disks: (series: Series) => { name?: string; capacity?: number; slot?: number } = () => ({}),
) {
  const computers = seriesColours(options(charts, "computer"))
  const sections = new Map<string, Measurement[]>()
  const empty: { chart: Chart; reason: string }[] = []
  for (const chart of charts) {
    const projectTracks = projectTrackColours(chart.series)
    const models = seriesColours(chart.series.flatMap(({ project, computer, model }) => !project && !computer && model ? [model] : []))
    const unsupported = DIMENSIONS.filter((key) => filters[key] && !chart.series.some((series) => series[key] !== null))
    const bounds = publishedRange(chart, today)
    const within = { from: Math.max(bounds.from, range.from), to: Math.min(bounds.to, range.to) }
    const cards = new Map<string, Track[]>()
    const diskSlots = new Map<string | null, number>()
    chart.series.forEach((series) => {
      const slot = diskSlots.get(series.computer) ?? 0
      diskSlots.set(series.computer, slot + 1)
      if (unsupported.length || !(within.from < within.to) || !DIMENSIONS.every((key) => !filters[key] || series[key] === filters[key])) return
      const disk = chart.id === "disk" ? disks(series) : {}
      const label = seriesName(disk.name ? { ...series, label: disk.name } : series, chart, grouping)
      const rows = trackRows(chart, series, label, within, today)
      if (!rows.some(({ value }) => value !== null)) return
      const id = seriesId(series)
      const projectColour = projects.get(series.project ?? "")
      const colour = projectTracks.get(id) ?? (projectColour !== undefined ? { project: projectColour }
        : chart.id === "disk" ? diskColour(disk.slot ?? slot)
        : series.computer ? (grouping === "computer" ? { kind: chart.id } : computers.get(series.computer)) ?? { kind: "neutral" }
        : (!series.project ? models.get(series.model ?? "") : undefined) ?? { kind: "neutral" })
      const section = grouping === "kind" ? "" : series[grouping] ?? ""
      const tracks = cards.get(section) ?? []
      if (!cards.has(section)) cards.set(section, tracks)
      const exportLabel = chart.id === "disk" && series.computer ? `${series.computer} · ${label}`
        : grouping === "computer" ? seriesName(series, chart, "kind") : label
      tracks.push({ id, series, label, exportLabel, computer: series.computer, colour, rows, capacity: disk.capacity })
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
