import { useId, useRef } from "react"
import { Info } from "lucide-react"
import { Trend } from "@/components/Trend"
import { utcRow, type TelemetryRange } from "@/data/telemetry"
import { secondsSince } from "@/lib/format"
import { useFormats } from "@/lib/locale"
import { metricInk } from "@/model/metricColours"
import { type Measurement, type Track } from "@/model/telemetryView"
import { TelemetryExport } from "./TelemetryExport"

const ink = "inline-block h-0 w-4 shrink-0 border-t-2"

/** List both the colour and the name of each independently switchable series. */
function SeriesSwitches({ tracks, shown, toggle }: { tracks: Track[]; shown: (id: number) => boolean; toggle: (id: number) => void }) {
  return (
    <div className="flex min-w-0 flex-wrap gap-x-2" aria-label="Series" role="group">
      {tracks.map(({ id, label, colour }) => (
        <button key={id} type="button" aria-pressed={shown(id)} onClick={() => toggle(id)}
          className="inline-flex min-h-10 min-w-0 max-w-full items-center gap-1 rounded px-1 text-left text-xs focus-visible:outline-2 focus-visible:outline-ring aria-pressed:font-medium aria-[pressed=false]:line-through">
          <span {...metricInk(colour)} className={`${ink} border-current ${colour.dashed ? "border-dashed" : ""}`} aria-hidden />
          <span className="min-w-0 wrap-anywhere">{label}</span>
        </button>
      ))}
    </div>
  )
}

/** Compare the selected lines on one time axis, exposing exact readings with a pointer or keys. */
function Picture({ tracks, label, span, step }: { tracks: Track[]; label: string; span: TelemetryRange; step: number }) {
  const { measure } = useFormats()
  const anchors = [...new Set(tracks.flatMap(({ rows }) => rows.map(({ at }) => at)))].sort((a, b) => a - b)
  const low = Math.min(...tracks.flatMap(({ rows }) => rows.flatMap(({ value }) => value ?? [])))
  const high = Math.max(...tracks.flatMap(({ rows }) => rows.flatMap(({ value }) => value ?? [])))
  if (!anchors.length || !Number.isFinite(low) || !Number.isFinite(high)) return null
  const from = Math.min(anchors[0]!, span.from)
  const to = Math.max(anchors.at(-1)!, span.to - step, from + 1)
  const positions = anchors.map((at) => (at - from) / (to - from))
  const lines = tracks.map(({ id, label, colour, rows }) => {
    const byTime = new Map(rows.map(({ at, value }) => [at, value]))
    return { label: `${id} ${label}`, colour, values: anchors.map((at) => byTime.get(at) ?? null) }
  })
  return (
    <div className="grid min-w-0 grid-cols-[auto_minmax(0,1fr)] gap-x-2">
      <div className="flex h-[140px] flex-col justify-between text-right text-xs tabular-nums text-muted-foreground" aria-label="Value axis">
        <span>{measure(high)}</span><span>{measure(low)}</span>
      </div>
      <Trend {...{ lines, label, positions }} range={[low, high]} height="h-[140px]"
        read={(i) => `${utcRow(anchors[i]!, step)} UTC · ${lines.map(({ values }, j) => `${tracks[j]!.label} ${values[i] == null ? "Missing" : measure(values[i]!)}`).join(" · ")}`} />
      <div className="col-start-2 flex flex-wrap justify-between gap-x-2 text-xs tabular-nums text-muted-foreground">
        <time>{utcRow(anchors[0]!, step)}</time>
        <time>{utcRow(anchors.at(-1)!, step)} UTC</time>
      </div>
    </div>
  )
}

/** One chart card, with separate disk pictures when multiple computers contribute. */
export function TelemetryCard({ entry, range, today, now, shown, toggle }: {
  entry: Measurement; range: TelemetryRange; today: number; now: number
  shown: (id: number) => boolean; toggle: (id: number) => void
}) {
  const id = useId()
  const info = useRef<HTMLDetailsElement>(null)
  const { duration, measure } = useFormats()
  const { chart, tracks } = entry
  const visible = tracks.filter((track) => shown(track.id))
  const latest = visible.flatMap(({ label, rows }) => rows.flatMap(({ at, value }) => value === null ? [] : [{ at, value, label }]))
    .reduce<{ at: number; value: number; label: string } | undefined>((last, next) =>
      !last || next.at > last.at ? next : last, undefined)
  const age = chart.through === null ? null : secondsSince(new Date(chart.through * 1000).toISOString(), now)
  const pictures = new Map<string, Track[]>()
  for (const track of tracks) {
    const key = chart.id === "disk" ? track.computer ?? "All computers" : ""
    const prior = pictures.get(key)
    if (prior) prior.push(track)
    else pictures.set(key, [track])
  }
  return (
    <section aria-labelledby={id} className="grid min-w-0 gap-2 rounded-xl border bg-card p-3">
      <div className="flex min-w-0 items-start gap-1">
        <div className="min-w-0 flex-1">
          <h3 id={id} className="font-semibold wrap-anywhere">{chart.title} <span className="text-xs font-normal text-muted-foreground">· {chart.unit}</span></h3>
          {latest && <p className="flex flex-wrap items-baseline gap-x-2 text-xl font-semibold tabular-nums">{measure(latest.value)}
            {visible.length > 1 && <span className="text-xs font-normal text-muted-foreground wrap-anywhere">{latest.label}</span>}
          </p>}
        </div>
        <details ref={info} className="relative" onKeyDown={(event) => {
          if (event.key === "Escape" && info.current?.open) {
            event.preventDefault()
            info.current.open = false
            info.current.querySelector("summary")?.focus()
          }
        }}>
          <summary aria-label={`About ${chart.title}`} className="flex size-10 cursor-pointer list-none items-center justify-center rounded-md hover:bg-muted">
            <Info className="size-4" aria-hidden />
          </summary>
          <div className="absolute right-0 z-10 grid w-56 gap-1 rounded-xl border bg-card p-3 text-xs wrap-anywhere">
            <p>{chart.source} · {age === null ? "Source age unknown" : `Last observation ${duration(age)} ago`}</p>
            <p>{chart.missing}</p>
          </div>
        </details>
        <TelemetryExport {...{ chart, tracks: visible, pageRange: range, today }} />
      </div>
      {chart.reason && <p className="text-xs text-warn wrap-anywhere">{chart.reason}</p>}
      {[...pictures].map(([computer, lines]) => (
        <div key={computer} className="grid min-w-0 gap-1 border-t pt-1">
          {computer && <p className="text-xs font-medium wrap-anywhere">{computer}</p>}
          <SeriesSwitches tracks={lines} {...{ shown, toggle }} />
          <Picture tracks={lines.filter(({ id }) => shown(id))} label={[chart.title, computer].filter(Boolean).join(" · ")}
            span={range} step={chart.step} />
        </div>
      ))}
    </section>
  )
}
