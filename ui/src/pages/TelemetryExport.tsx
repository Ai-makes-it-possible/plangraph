import { useEffect, useId, useMemo, useRef, useState } from "react"
import { Download, X } from "lucide-react"
import { Button } from "@/components/ui/button"
import { exportRows, DAY, HOUR, telemetryCsv, telemetryRecords, utcDay, utcRow, type Chart, type TelemetryRange, type TrendRow } from "@/data/telemetry"
import { useFormats } from "@/lib/locale"
import { fromUtcInput, publishedRange, trackRows, utcInput, type Track } from "@/model/telemetryView"
import { TelemetryDates } from "./TelemetryControls"

/** Inspect and download the same selected rows as CSV or JSON. */
export function TelemetryExport({ chart, tracks, pageRange, today }: {
  chart: Chart; tracks: Track[]; pageRange: TelemetryRange; today: number
}) {
  const label = useId()
  const trigger = useRef<HTMLButtonElement>(null)
  const dialog = useRef<HTMLDialogElement>(null)
  const [dates, setDates] = useState({ from: "", to: "" })
  const [format, setFormat] = useState("csv")
  const [open, setOpen] = useState(false)
  const { number } = useFormats()
  const bounds = publishedRange(chart, today)
  const range = { from: fromUtcInput(dates.from), to: fromUtcInput(dates.to) }
  const rows = useMemo(() => open ? tracks.flatMap(({ series, label, exportLabel }) =>
    trackRows(chart, series, exportLabel ?? label, publishedRange(chart, today), today)) : [], [chart, tracks, today, open])
  const filtered = exportRows(rows, range)
  const error = !(range.from < range.to) ? "Enter an end after the start."
    : range.from < bounds.from || range.to > bounds.to ? "Choose a range within the publication."
    : !filtered.length ? "No rows in this range." : null
  useEffect(() => {
    if (open) dialog.current?.showModal()
  }, [open])
  const show = () => {
    const from = Math.max(pageRange.from, bounds.from)
    const to = Math.min(pageRange.to, bounds.to)
    setDates({ from: utcInput(Math.min(from, to)), to: utcInput(to) })
    setOpen(true)
  }
  const download = () => {
    const contents = format === "csv" ? telemetryCsv(rows, chart.step, range, chart.unit)
      : JSON.stringify(telemetryRecords(rows, chart.step, range), null, 2)
    const link = document.createElement("a")
    const url = URL.createObjectURL(new Blob([contents], {
      type: format === "csv" ? "text/csv;charset=utf-8" : "application/json",
    }))
    link.href = url
    const part = (value: string) => value.replaceAll(":", "")
    link.download = `telemetry-${chart.id}-${part(dates.from)}-${part(dates.to)}.${format}`
    document.body.append(link)
    link.click()
    link.remove()
    // Chromium can begin reading after the click and dialog have finished.
    setTimeout(() => URL.revokeObjectURL(url), 60_000)
  }
  return (
    <>
      <Button ref={trigger} type="button" size="icon-lg" variant="ghost" aria-label={`Export ${chart.title}`}
        aria-haspopup="dialog" onClick={show}><Download aria-hidden /></Button>
      <dialog ref={dialog} aria-labelledby={label} className="fixed inset-0 m-auto max-h-[88dvh] w-[min(36rem,calc(100%-1.5rem))] overflow-y-auto rounded-xl border bg-card p-3 text-foreground backdrop:bg-black/50"
        onClose={() => { setOpen(false); trigger.current?.focus() }}>
        {open && <div className="grid min-w-0 gap-2">
          <div className="flex items-center justify-between gap-2">
            <h2 id={label} className="text-base font-semibold">Export {chart.title}</h2>
            <Button size="icon-lg" variant="ghost" aria-label="Close export" onClick={() => dialog.current?.close()}><X aria-hidden /></Button>
          </div>
          <p className="text-xs text-muted-foreground">
            Published {utcInput(bounds.from).replace("T", " ")} through {utcInput(bounds.to - chart.step).replace("T", " ")} UTC
            {chart.step === DAY ? " · one value per day" : chart.step === HOUR ? " · one value per hour" : " · one value per 5 minutes"}
          </p>
          <TelemetryDates {...dates} bounds={bounds} change={(change) => setDates((prior) => ({ ...prior, ...change }))} />
          <div className="flex flex-wrap items-end gap-2">
            <label className="grid gap-1 text-xs">
              Format
              <select className="h-10 rounded-md border bg-card px-2 text-sm" value={format} onChange={(event) => setFormat(event.target.value)}>
                <option value="csv">CSV</option><option value="json">JSON</option>
              </select>
            </label>
            <Button type="button" className="h-10" disabled={!!error} onClick={download}>Download</Button>
            <p role="status" className={`my-auto text-sm ${error ? "text-warn" : "text-muted-foreground"}`}>
              {error ?? `${number(filtered.length)} ${filtered.length === 1 ? "row" : "rows"}`}
            </p>
          </div>
          {!error && <ExportTable rows={filtered} step={chart.step} unit={chart.unit} />}
        </div>}
      </dialog>
    </>
  )
}

/** Keep missing observations distinguishable from measured zeros in the preview. */
function ExportTable({ rows, step, unit }: { rows: TrendRow[]; step: number; unit: string }) {
  const { measure, number } = useFormats()
  return (
    <table className="w-full table-fixed text-left text-xs">
      <thead><tr><th className="w-1/2">{step === DAY ? "UTC date" : step === HOUR ? "UTC hour" : "UTC time"}</th><th>Value ({unit})</th><th>Samples</th></tr></thead>
      <tbody className="divide-y">
        {rows.map(({ at, until, label, value, samples }, i) => (
          <tr key={i}>
            <th scope="row" className="py-1 pr-2 font-normal wrap-anywhere">
              {utcRow(at, step)}{until !== null && ` to ${utcDay(until - DAY)}`}
              {label && <span className="block text-muted-foreground">{label}</span>}
            </th>
            <td className="wrap-anywhere pr-1">{value === null ? "Missing" : measure(value)}</td>
            <td>{samples ? number(samples) : "—"}</td>
          </tr>
        ))}
      </tbody>
    </table>
  )
}
