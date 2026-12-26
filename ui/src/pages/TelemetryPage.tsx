import { useEffect, useState } from "react"
import { Trend } from "@/components/Trend"
import { loadFile, type Loaded } from "@/data/load"
import { chartRows, DAY, DIMENSIONS, HOUR, options, readTelemetry, telemetryCsv, utcDay, utcRow, type Chart, type Filters, type TrendRow } from "@/data/telemetry"
import { secondsSince } from "@/lib/format"
import { useFormats } from "@/lib/locale"
import { useNow } from "@/lib/useNow"
import { Note } from "@/shell/Note"

const EMPTY_FILTERS: Filters = { project: "", computer: "", model: "" }
const names = { project: "Project", computer: "Computer", model: "Model" }
const daySpans = [1, 7, 30]

/** Fetch the release's bounded telemetry only on entry to this route. */
export function TelemetryPage() {
  const { date, number } = useFormats()
  const [file, setFile] = useState<Loaded<ReturnType<typeof readTelemetry>>>()
  useEffect(() => {
    void loadFile("./telemetry.json", readTelemetry).then(setFile)
  }, [])
  const [days, setDays] = useState(7)
  const [filters, setFilters] = useState<Filters>(EMPTY_FILTERS)
  const now = useNow()
  return (
    <div className="mx-auto flex max-w-5xl flex-col gap-4 p-3 sm:p-5">
      <h1 className="text-xl font-semibold">Telemetry</h1>
      {!file && <Note>Loading telemetry…</Note>}
      {file && !file.ok && <Note>Telemetry is not measured yet. The publication could not be read.</Note>}
      {file?.ok && (
        <>
          <div className="flex flex-wrap gap-x-4 gap-y-2">
            <Picker label="Span" value={String(days)} choices={daySpans.map((n) => [String(n), n === 1 ? "Today" : `${number(n)} days`])} select={(value) => setDays(Number(value))} />
            {DIMENSIONS.map((key) => {
              const choices = options(file.data.charts, key)
              return choices.length > 0 && (
                <Picker key={key} label={names[key]} value={filters[key]} choices={[["", "All"], ...choices.map((value): [string, string] => [value, value])]} select={(value) => setFilters({ ...filters, [key]: value })} />
              )
            })}
          </div>
          <p className="text-xs text-muted-foreground">
            {date(utcDay(file.data.today - (days - 1) * DAY))} through {date(utcDay(file.data.today))} UTC
          </p>
          {file.data.charts.map((chart) => (
            <Measurement key={chart.id} chart={chart} filters={filters} days={days} today={file.data.today} now={now} />
          ))}
        </>
      )}
    </div>
  )
}

/** Use native selects for readable, keyboard-friendly filters at every width. */
function Picker({ label, value, choices, select }: {
  label: string; value: string; choices: readonly (readonly [string, string])[]; select: (value: string) => void;
}) {
  return (
    <label className="flex min-w-0 max-w-full flex-col gap-1 text-xs font-medium">
      {label}
      <select className="h-10 min-w-0 max-w-full rounded-md border bg-card px-2 text-sm" value={value} onChange={(event) => select(event.target.value)}>
        {choices.map(([id, name]) => <option key={id} value={id}>{name}</option>)}
      </select>
    </label>
  )
}

/** Expose source coverage, a colour-independent trend and the exact values behind it. */
function Measurement({ chart, filters, days, today, now }: {
  chart: Chart; filters: Filters; days: number; today: number; now: number;
}) {
  const { duration } = useFormats()
  const rows = chartRows(chart, filters, today - (days - 1) * DAY, today)
  const hasData = rows.some((row) => row.value !== null)
  // A named source failure takes the place of an empty chart and its empty table.
  const blank = !hasData && chart.reason !== null
  const age = chart.through === null ? null : secondsSince(new Date(chart.through * 1000).toISOString(), now)
  const labels = [...new Set(rows.map((row) => row.label))]
  const unsupported = DIMENSIONS.filter((key) => filters[key] && !chart.series.some((series) => series[key] !== null))
  return (
    <section aria-labelledby={`chart-${chart.id}`} className="grid min-w-0 gap-2 rounded-lg border bg-card p-3">
      <h2 id={`chart-${chart.id}`} className="font-semibold">{chart.title} <span className="text-xs font-normal text-muted-foreground">· {chart.unit}</span></h2>
      <p className="text-xs text-muted-foreground">{chart.source} · {age === null ? "Source age unknown" : `Last observation ${duration(age)} ago`}</p>
      {chart.reason && <p className="rounded border border-dashed p-2 text-sm font-medium">{chart.reason}</p>}
      <p className="text-sm text-muted-foreground">{!hasData && !blank && <strong>No data in this span. </strong>}{chart.missing}</p>
      {unsupported.length > 0 && <p className="text-xs text-muted-foreground">No {unsupported.map((key) => names[key].toLowerCase()).join(", ")} breakdown for this source.</p>}
      {hasData && labels.map((label) => {
        const points = rows.filter((row) => row.label === label)
        const values = chart.step === HOUR
          ? points.map((point) => point.value)
          : Array.from({ length: days }, (_, index) => points.find((point) => Math.max(point.at, today - (days - 1) * DAY) === today - (days - 1 - index) * DAY)?.value ?? null)
        return (
          <div key={label} className="grid gap-1">
            {label && <p className="text-xs font-medium">{label}</p>}
            <Trend label={label ? `${chart.title} · ${label}` : chart.title} values={values} />
          </div>
        )
      })}
      {!blank && (
        <>
          <details>
            <summary className="flex h-10 min-w-10 cursor-pointer items-center text-sm font-medium">Data table</summary>
            <Table rows={rows} step={chart.step} />
          </details>
          <a className="flex h-10 w-fit items-center rounded-md border px-3 text-sm font-medium" download={`telemetry-${chart.id}.csv`} href={`data:text/csv;charset=utf-8,${encodeURIComponent(telemetryCsv(rows, chart.step))}`}>Download CSV</a>
        </>
      )}
    </section>
  )
}

/** Report real zeros, missing points and sample counts as separate values in the table. */
function Table({ rows, step }: { rows: TrendRow[]; step: number }) {
  const { date, measure, number } = useFormats()
  return (
    <table className="w-full table-fixed text-left text-xs">
      <thead><tr><th className="w-1/2">{step === HOUR ? "UTC hour" : "UTC date"}</th><th>Value</th><th>Samples</th></tr></thead>
      <tbody className="divide-y">
        {rows.map(({ at, until, label, value, samples }) => (
          <tr key={`${label}-${at}`}>
            <th scope="row" className="py-1 pr-2 font-normal">
              {date(utcRow(at, step)) ?? utcRow(at, step)}{until !== null && ` to ${date(utcDay(until - DAY))}`}
              {label && <span className="block text-muted-foreground">{label}</span>}
            </th>
            <td className="break-words pr-1">{value === null ? "Missing" : measure(value)}</td>
            <td>{samples ? number(samples) : "—"}</td>
          </tr>
        ))}
      </tbody>
    </table>
  )
}
