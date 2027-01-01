import { GIB } from "@/lib/format"
import { list, need, num, raw, str, table } from "./check"

export const DAY = 86_400
export const HOUR = 3600
export const FIVE_MINUTES = 300

export type Dimension = "project" | "computer" | "model"
export type Filters = Record<Dimension, string>
export const DIMENSIONS: Dimension[] = ["project", "computer", "model"]

interface Point {
  at: number
  value: number
  samples: number
  until: number | null
}

export interface Series extends Record<Dimension, string | null> {
  label: string | null
  values: Point[]
}

export interface Chart {
  id: string
  title: string
  unit: string
  source: string
  through: number | null
  missing: string
  /** The source that is missing, unreadable or out of date. */
  reason: string | null
  /** Seconds between rows: a day, or an hour. */
  step: number
  average: boolean
  bounds?: TelemetryRange
  series: Series[]
}

export interface DriveForecast {
  index: number
  status: string
  full: boolean
  at: number | null
}

/** Read estimates keyed to the same inventory generation and disk ordinals. */
function readDriveForecasts(value: unknown) {
  const forecast = raw(value)
  const inventoryAt = str(forecast.inventory_at)
  if (!inventoryAt) return null
  const hosts = list(forecast.hosts).flatMap((host) => {
    const entry = raw(host)
    const name = str(entry.host)
    if (!name) return []
    const disks = list(entry.disks).flatMap((value): DriveForecast[] => {
      const disk = raw(value)
      const index = num(disk.index)
      const status = str(disk.status)
      const at = num(disk.at)
      if (index === null || !Number.isSafeInteger(index) || index < 0 || !status) return []
      return [{ index, status, full: disk.full === true, at: at !== null && Math.abs(at) <= 8.64e12 ? at : null }]
    })
    return [{ host: name, disks }]
  })
  return { inventoryAt, hosts }
}

/** Read only bounded telemetry points and series dimensions. */
export function readTelemetry(value: unknown) {
  const file = need(value, "charts")
  const today = num(file.today)
  if (today === null) throw new Error("Telemetry date missing")
  const charts = table(file.charts).flatMap((value): Chart[] => {
    const row = raw(value)
    const id = str(row.id)
    const title = str(row.title)
    const unit = str(row.unit)
    const source = str(row.source)
    if (!id || !title || !unit || !source) return []
    const series = table(row.series).map((value): Series => {
      const entry = raw(value)
      const values = table(entry.values).flatMap((value): Point[] => {
        const item = raw(value)
        const at = num(item.at)
        const valueNumber = num(item.value)
        const samples = num(item.samples)
        return at === null || valueNumber === null || samples === null || samples < 1
          ? []
          : [{ at, value: valueNumber, samples, until: num(item.until) }]
      })
      return { project: str(entry.project), computer: str(entry.computer), model: str(entry.model), label: str(entry.label), values }
    })
    const step = num(row.step) === HOUR ? HOUR : DAY
    return [{ id, title, unit, source, series, step, reason: str(row.reason), average: row.average === true, through: num(row.through), missing: str(row.missing) ?? "Coverage unknown." }]
  })
  return { today, generatedAt: num(file.generated_at), charts, driveForecasts: readDriveForecasts(file.drive_forecasts) }
}

/** Offer filters only for dimensions supplied by the published data. */
export function options(charts: Chart[], dimension: Dimension) {
  return [...new Set(charts.flatMap((chart) => chart.series.flatMap((series) => series[dimension] ?? [])))].sort()
}

export interface TrendRow {
  at: number
  until: number | null
  value: number | null
  samples: number
  label: string
}

/** Apply dimensions that this chart actually carries, then aggregate or retain its separate load tracks. */
export function chartRows(chart: Chart, filters: Filters, start: number, today: number): TrendRow[] {
  const active = DIMENSIONS.filter((key) => filters[key] && chart.series.some((series) => series[key] !== null))
  const matches = chart.series.filter((series) => active.every((key) => series[key] === filters[key]))
  const groups = new Map<string, Map<number, TrendRow>>()
  const load = ["cpu", "memory", "disk", "writers"].includes(chart.id)
  // Hourly values are published for one week, so their rows end with the newest observation.
  const { step } = chart
  const through = chart.through === null ? start - step : Math.floor(chart.through / step) * step
  const end = chart.bounds ? chart.bounds.to - step : step === DAY ? today : Math.min(today + DAY - step, through)
  const begin = chart.bounds ? Math.max(start, chart.bounds.from) : step === DAY ? start : Math.max(start, end - 7 * DAY)
  for (const series of matches) {
    const label = series.label ?? (load ? series.computer ?? "" : "")
    const days = groups.get(label) ?? new Map<number, TrendRow>()
    for (const point of series.values) {
      if (point.at > end || (point.at < start && (start === today || (point.until ?? 0) <= start))) continue
      const prior = days.get(point.at)
      const weight = chart.average ? point.samples : 1
      days.set(point.at, {
        ...point, label, value: (prior?.value ?? 0) + point.value * weight, samples: (prior?.samples ?? 0) + point.samples,
      })
    }
    groups.set(label, days)
  }
  if (groups.size === 0) groups.set("", new Map())
  return [...groups].flatMap(([label, measured]) => {
    const days: TrendRow[] = [...measured.values()].filter((entry) => entry.at < start)
    for (let at = begin; at <= end; at += step) {
      const point = measured.get(at)
      // A stored week covers its full interval, so it is one table row and one chart marker.
      if (!point && [...measured.values()].some((entry) => entry.until !== null && at > entry.at && at < entry.until)) continue
      if (!point) days.push({ at, until: null, value: null, samples: 0, label })
      else days.push({ ...point, value: chart.average && point.value !== null ? point.value / point.samples : point.value })
    }
    return days
  })
}

/** Format calendar days in UTC, independent of the reader's timezone. */
export const utcDay = (seconds: number) => new Date(seconds * 1000).toISOString().slice(0, 10)
/** The UTC day in words, such as `12 January`. */
export const utcDayWords = (seconds: number) =>
  new Date(seconds * 1000).toLocaleDateString("en-GB", { day: "numeric", month: "long", timeZone: "UTC" })

/** Name the start of a row: its day, and its hour in an hourly chart. */
export const utcRow = (seconds: number, step: number) =>
  step < DAY ? `${utcDay(seconds)} ${new Date(seconds * 1000).toISOString().slice(11, 16)}` : utcDay(seconds)

export interface TelemetryRange { from: number; to: number }

/** Select export rows using their start and an exclusive upper bound. */
export const exportRows = (rows: TrendRow[], range: TelemetryRange) =>
  rows.filter(({ at }) => at >= range.from && at < range.to)

/** Name the UTC column at the exported resolution. */
const timeColumn = (step: number) => step === DAY ? "day_utc" : step === HOUR ? "hour_utc" : "minute_utc"

/** Share the same column names and values between CSV and JSON. */
export function telemetryRecords(rows: TrendRow[], step = DAY, range?: TelemetryRange) {
  return (range ? exportRows(rows, range) : rows).map((row) => ({
    [timeColumn(step)]: utcRow(row.at, step),
    end_utc_exclusive: row.until === null ? null : utcDay(row.until),
    series: row.label,
    value: row.value,
    observations: row.samples || null,
  }))
}

/** Export the selected table including empty observations and weekly interval ends. */
export function telemetryCsv(rows: TrendRow[], step = DAY, range?: TelemetryRange, unit?: string) {
  const valueColumn = unit === GIB ? "value_gib" : "value"
  const quote = (s: string) => `"${s.replaceAll('"', '""')}"`
  return [
    `${timeColumn(step)},end_utc_exclusive,series,${valueColumn},observations`,
    ...telemetryRecords(rows, step, range).map((row) => [
      row[timeColumn(step)], row.end_utc_exclusive ?? "", quote(row.series), row.value ?? "", row.observations ?? "",
    ].join(",")),
  ].join("\r\n") + "\r\n"
}
