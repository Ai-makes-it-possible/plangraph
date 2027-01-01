import { chartRows, DAY, DIMENSIONS, HOUR, type Chart, type Filters, type Series, type TelemetryRange, type TrendRow } from "@/data/telemetry"
import { diskColour, seriesColour, SERIES_STYLE_COUNT, type MetricColour } from "./metricColours"

import { diskOrdinal } from "./telemetryResources"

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
  freeGb?: number | null
  limitGb?: number | null
  insideLinux?: boolean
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

/** Disks share a plot only when their computer and value scale agree. */
export function plotKey(chart: Chart, computer: string | null, capacity?: number) {
  return chart.id === "disk" ? JSON.stringify([computer, !!capacity]) : ""
}

const identityOrder = new Intl.Collator("en", { numeric: true })

/** Sort identifiers the same way in every reader locale, including exact ties in collation. */
function orderedIds(ids: Iterable<string>) {
  return [...new Set(ids)].sort((a, b) => identityOrder.compare(a, b) || (a < b ? -1 : Number(a > b)))
}

/** Share palette positions across cards, using the full publication before range substitution. */
function paletteSlots(charts: Chart[], published: Chart[], computers: readonly string[]) {
  const known = orderedIds(published.filter(({ id }) => id !== "disk").flatMap(({ series }) => series.map(seriesId))
    .concat(computers.map((computer) => JSON.stringify([computer, null, null, null]))))
  const slots = new Map(known.map((id, index) => [id, index]))
  for (const id of orderedIds(charts.filter(({ id }) => id !== "disk").flatMap(({ series }) => series.map(seriesId)))) {
    if (!slots.has(id)) slots.set(id, slots.size)
  }
  return slots
}

/** Keep preferred styles when possible and use free styles when distant positions coincide. */
function chartColours(series: Series[], slots: ReadonlyMap<string, number>) {
  const ids = [...new Set(series.map(seriesId))].sort((a, b) => slots.get(a)! - slots.get(b)!)
  const preferred = ids.map((id) => slots.get(id)! % SERIES_STYLE_COUNT)
  const reserved = new Set(preferred.slice(0, SERIES_STYLE_COUNT))
  const free = Array.from({ length: SERIES_STYLE_COUNT }, (_, index) => index).filter((index) => !reserved.has(index))
  const used = new Set<number>()
  return new Map(ids.map((id, index) => {
    const position = preferred[index]!
    const style = used.has(position) && index < SERIES_STYLE_COUNT ? free.shift() ?? position : position
    used.add(style)
    return [id, seriesColour(style)]
  }))
}

type DiskDetails = { name?: string; capacity?: number; freeGb?: number | null; limitGb?: number | null; insideLinux?: boolean }

/** Retain published disk slots and assign legacy labels to unused slots within their plot. */
function diskColours(chart: Chart, details: ReadonlyMap<Series, DiskDetails>) {
  const occupied = new Map<string, Set<number>>()
  const tracks = chart.series.map((series) => ({
    id: seriesId(series), slot: diskOrdinal(series), plot: plotKey(chart, series.computer, details.get(series)?.capacity),
  }))
  for (const { plot, slot } of tracks) {
    const slots = occupied.get(plot) ?? new Set<number>()
    if (slot !== undefined) slots.add(slot)
    occupied.set(plot, slots)
  }
  const colours = new Map(tracks.flatMap(({ id, slot }) => slot === undefined ? [] : [[id, diskColour(slot)] as const]))
  const byId = new Map(tracks.map((track) => [track.id, track]))
  for (const id of orderedIds(byId.keys())) {
    if (colours.has(id)) continue
    const slots = occupied.get(byId.get(id)!.plot)!
    let slot = 0
    while (slots.has(slot)) slot++
    slots.add(slot)
    colours.set(id, diskColour(slot))
  }
  return colours
}

/** Place every matching original series in one card under the selected grouping. */
export function telemetryView(charts: Chart[], filters: Filters, grouping: TelemetryGroup, range: TelemetryRange, today: number,
  disks: (series: Series) => DiskDetails = () => ({}), published = charts, computers: readonly string[] = [],
) {
  const sections = new Map<string, Measurement[]>()
  const empty: { chart: Chart; reason: string }[] = []
  const slots = paletteSlots(charts, published, computers)
  for (const chart of charts) {
    const details = new Map(chart.id === "disk" ? chart.series.map((series) => [series, disks(series)]) : [])
    const colours = chart.id === "disk" ? diskColours(chart, details) : chartColours(chart.series, slots)
    const unsupported = DIMENSIONS.filter((key) => filters[key] && !chart.series.some((series) => series[key] !== null))
    const bounds = publishedRange(chart, today)
    const within = { from: Math.max(bounds.from, range.from), to: Math.min(bounds.to, range.to) }
    const cards = new Map<string, Track[]>()
    chart.series.forEach((series) => {
      if (unsupported.length || !(within.from < within.to) || !DIMENSIONS.every((key) => !filters[key] || series[key] === filters[key])) return
      const disk = details.get(series) ?? {}
      const label = seriesName(disk.name ? { ...series, label: disk.name } : series, chart, grouping)
      const rows = trackRows(chart, series, label, within, today)
      if (!rows.some(({ value }) => value !== null)) return
      const id = seriesId(series)
      const section = grouping === "kind" ? "" : series[grouping] ?? ""
      const tracks = cards.get(section) ?? []
      if (!cards.has(section)) cards.set(section, tracks)
      const exportLabel = chart.id === "disk" && series.computer ? `${series.computer} · ${label}`
        : grouping === "computer" ? seriesName(series, chart, "kind") : label
      tracks.push({ id, series, label, exportLabel, computer: series.computer, colour: colours.get(id)!, rows,
        capacity: disk.capacity, freeGb: disk.freeGb, limitGb: disk.limitGb, insideLinux: disk.insideLinux })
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
