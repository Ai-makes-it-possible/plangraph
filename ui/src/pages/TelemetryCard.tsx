import { useId, useRef } from "react"
import { Info } from "lucide-react"
import { Trend, TrendSwatch } from "@/components/Trend"
import { DAY, type Chart, type TelemetryRange } from "@/data/telemetry"
import { compactStorage, GIB, secondsSince } from "@/lib/format"
import { useFormats } from "@/lib/locale"
import { plotKey, telemetryAxis, type Measurement, type TelemetryGroup, type Track } from "@/model/telemetryView"
import { driveAmount } from "@/model/telemetryResources"
import { TelemetryExport } from "./TelemetryExport"

type Formats = ReturnType<typeof useFormats>

/** The newest measured row, ignoring gaps at the end. */
const newest = (track: Track) => track.rows.findLast(({ value }) => value !== null)

/** Use hours for seconds and percent for disks with known capacity. */
function reading(value: number, chart: Chart, { significant, storageNumber }: Formats, capacity?: number) {
  return capacity ? `${significant(Math.round(value / capacity * 100))} %`
    : chart.unit === "seconds" ? `${significant(value / 3600)} h`
    : chart.unit === GIB ? compactStorage(value, null, storageNumber) : significant(value)
}

/** Add used and total storage to a percentage and name partial daily sums. */
function latestText(track: Track, chart: Chart, today: number, formats: Formats) {
  const row = newest(track)
  if (row?.value == null) return null
  const value = reading(row.value, chart, formats, track.capacity)
  const size = track.capacity && compactStorage(row.value, track.capacity, formats.storageNumber)
  const partial = chart.step === DAY && !chart.average && row.until === null && row.at === today
  return `${value}${size ? ` · ${size}` : ""}${partial ? " · today so far" : ""}`
}

/** A line needs at least two measured rows from the same series. */
const canPlot = (tracks: Track[]) => tracks.some(({ rows }) => rows.filter(({ value }) => value !== null).length >= 2)

/** Group disk tracks by computer and keep percentage and absolute scales separate. */
function pictureGroups({ chart, tracks }: Measurement) {
  const pictures = new Map<string, Track[]>()
  for (const track of tracks) {
    const key = plotKey(chart, track.computer, track.capacity)
    const prior = pictures.get(key)
    if (prior) prior.push(track)
    else pictures.set(key, [track])
  }
  return pictures
}

/** Keep cards in place when their plotted series are switched off. */
export const hasPicture = ({ tracks }: Measurement) => canPlot(tracks)

/** Compare selected lines on a zero-based scale and expose readings with pointer or keys. */
function Picture({ tracks, label, axis, chart, suggestWeek }: {
  tracks: Track[]; label: string; axis: TelemetryRange & { shortened: boolean }; chart: Chart; suggestWeek: boolean
}) {
  const formats = useFormats()
  const { axisDate, axisTime, significant } = formats
  if (!tracks.length) return null
  if (!canPlot(tracks) || axis.from >= axis.to) {
    return <p className="text-xs text-muted-foreground">{chart.step === DAY
      ? `One reading so far.${suggestWeek ? " Choose 7 days for a line." : ""}` : "Only one reading per series in this range."}</p>
  }
  const measured = tracks.flatMap(({ rows }) => rows.filter(({ value }) => value !== null))
  const { from, to, shortened } = axis
  const anchors = [...new Set(tracks.flatMap(({ rows }) => rows.map(({ at }) => at)))].filter((at) => at >= from && at <= to).sort((a, b) => a - b)
  const positions = anchors.map((at) => (at - from) / (to - from))
  const percent = tracks.every(({ capacity }) => !!capacity)
  const lines = tracks.map(({ id, label, colour, rows, capacity }) => {
    const byTime = new Map(rows.map(({ at, value }) => [at, value === null || !capacity ? value : value / capacity * 100]))
    return { label: `${id} ${label}`, colour, values: anchors.map((at) => byTime.get(at) ?? null) }
  })
  const high = percent ? 100 : Math.max(1, ...measured.map(({ value }) => value!))
  const format = (value: number) => percent ? `${significant(Math.round(value))} %` : reading(value, chart, formats)
  const date = (at: number) => axisDate(at * 1000)
  const clock = (at: number) => axisTime(at * 1000)
  const time = (at: number) => chart.step === DAY ? date(at) : `${date(at)} ${clock(at)}`
  return (
    <div className="grid min-w-0 grid-cols-[auto_minmax(0,1fr)] gap-x-2">
      <div className="flex h-[140px] flex-col justify-between text-right text-xs tabular-nums text-muted-foreground" aria-label="Value axis">
        <span>{format(high)}</span><span>{format(0)}</span>
      </div>
      <Trend {...{ lines, label, positions }} range={[0, high]} height="h-[140px]"
        read={(i) => `${time(anchors[i]!)} UTC · ${lines.map(({ values }, j) => `${tracks[j]!.label} ${values[i] == null ? "Missing" : format(values[i]!)}`).join(" · ")}`} />
      <div className="col-start-2 flex flex-wrap justify-between gap-x-2 text-xs tabular-nums text-muted-foreground">
        <span>{shortened && "since "}<time>{time(from)}</time></span>
        <time>{time(to)}{chart.step < DAY && " UTC"}</time>
      </div>
    </div>
  )
}

/** Show each latest value beside its switch, with separate disk scales per computer. */
export function TelemetryCard({ entry, range, today, publishedAt, now, grouping, shown, toggle }: {
  entry: Measurement; range: TelemetryRange; today: number; publishedAt: number | null; now: number; grouping: TelemetryGroup
  shown: (id: Track["id"]) => boolean; toggle: (id: Track["id"]) => void
}) {
  const id = useId()
  const info = useRef<HTMLDetailsElement>(null)
  const formats = useFormats()
  const { chart, tracks } = entry
  const single = tracks.length === 1 ? tracks[0] : undefined
  const visible = single ? tracks : tracks.filter((track) => shown(track.id))
  const age = chart.through === null ? null : secondsSince(new Date(chart.through * 1000).toISOString(), now)
  const observations = visible.flatMap(({ rows }) => rows.filter(({ value }) => value !== null).map(({ at }) => at))
  const publication = publishedAt ?? (chart.step < DAY ? chart.through : null)
  const axis = telemetryAxis(range, chart.step, publication, Math.min(range.to, ...observations))
  const pictures = pictureGroups(entry)
  const unit = chart.unit === "seconds" || chart.unit === GIB || tracks.every(({ capacity }) => capacity) ? "" : chart.unit
  return (
    <section aria-labelledby={id} className={`grid min-w-0 content-start gap-2 rounded-xl border bg-card p-3 ${chart.id === "disk" && hasPicture(entry) ? "min-[1100px]:col-span-2" : ""}`}>
      <div className="flex min-w-0 items-start gap-1">
        <div className="min-w-0 flex-1">
          <h3 id={id} className="font-semibold wrap-anywhere">{chart.title}{unit && <span className="text-xs font-normal text-muted-foreground"> · {unit}</span>}</h3>
          {single && <>
            <p className="text-xl font-semibold tabular-nums">{latestText(single, chart, today, formats)}</p>
            {chart.id === "disk" && <p className="text-xs text-muted-foreground wrap-anywhere">{single.label}</p>}
          </>}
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
          <div className="absolute right-0 z-10 grid max-h-64 w-56 gap-1 overflow-auto rounded-xl border bg-card p-3 text-xs wrap-anywhere">
            <p>{chart.source} · {age === null ? "Source age unknown" : `Last observation ${formats.duration(age)} ago`}</p>
            <p>{chart.missing}</p>
            {chart.id === "disk" && <ul className="mt-1 divide-y">
              {tracks.map((track) => <li key={track.id} className="py-1">
                <span className="block font-medium">{[track.computer, track.label].filter(Boolean).join(" · ")}</span>
                {track.insideLinux && "Inside Linux · "}Free {driveAmount(track.freeGb, formats.storageNumber)} · Keep free {driveAmount(track.limitGb, formats.storageNumber, "not set")}
              </li>)}
            </ul>}
          </div>
        </details>
        <TelemetryExport {...{ chart, tracks: visible, pageRange: range, today }} />
      </div>
      {chart.reason && <p className="text-xs text-warn wrap-anywhere">{chart.reason}</p>}
      <div className={`grid min-w-0 gap-3 ${chart.id === "disk" && pictures.size > 1 ? "min-[700px]:grid-cols-2" : ""}`}>
        {[...pictures].map(([key, lines]) => {
          const computer = chart.id === "disk" && grouping !== "computer" ? lines[0]?.computer : null
          return <div key={key} className="grid min-w-0 content-start gap-1 border-t pt-1">
            {computer && <p className="text-xs font-medium wrap-anywhere">{computer}</p>}
            {!single && <div className="flex min-w-0 flex-wrap gap-x-2" aria-label="Series" role="group">
              {lines.map((track) => <button key={track.id} type="button" aria-pressed={shown(track.id)} onClick={() => toggle(track.id)}
                className="inline-flex min-h-10 min-w-0 max-w-full items-center gap-1 rounded px-1 text-left text-xs focus-visible:outline-2 focus-visible:outline-ring aria-pressed:font-medium aria-[pressed=false]:line-through">
                <TrendSwatch colour={track.colour} point />
                <span className="min-w-0 wrap-anywhere">{track.label} <span className="tabular-nums text-muted-foreground">{latestText(track, chart, today, formats)}</span></span>
              </button>)}
              {new Set(lines.map(({ colour }) => JSON.stringify(colour))).size < lines.length &&
                <p className="basis-full text-xs text-muted-foreground">Line styles repeat.</p>}
            </div>}
            <Picture tracks={single ? lines : lines.filter(({ id }) => shown(id))} label={[chart.title, computer].filter(Boolean).join(" · ")}
              axis={axis} chart={chart} suggestWeek={range.to - range.from < 7 * DAY} />
          </div>
        })}
      </div>
    </section>
  )
}
