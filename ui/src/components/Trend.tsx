import { useState, type KeyboardEvent, type PointerEvent } from "react"
import { metricInk, trendMarker, trendStroke, type MetricColour } from "@/model/metricColours"

type Value = number | null
type Range = readonly [number, number]
export interface TrendLine {
  label: string
  values: readonly Value[]
  colour?: MetricColour
  fill?: boolean
}

/** Draw consecutive readings as separate paths so a missed reading remains a gap. */
export function trendPaths(values: readonly Value[], range?: Range, positions?: readonly number[]): string[] {
  const measured = values.filter((n): n is number => n !== null)
  if (!measured.length) return []
  const [low, high] = range ?? [Math.min(...measured), Math.max(...measured)]
  const paths: string[] = []
  let path = ""
  values.forEach((value, index) => {
    if (value === null) {
      if (path) paths.push(path)
      path = ""
      return
    }
    const x = 3 + (positions?.[index] ?? index / Math.max(1, values.length - 1)) * 294
    const y = high === low ? 24 : 44 - Math.min(1, Math.max(0, (value - low) / (high - low))) * 40
    const point = `${x.toFixed(2)} ${y.toFixed(2)}`
    path = path ? `${path.replace(/ h0$/, "")} L${point}` : `M${point} h0`
  })
  if (path) paths.push(path)
  return paths
}

/** Match the plotted stroke and, when shown, the isolated-point marker. */
export function TrendSwatch({ colour, point = false }: { colour: MetricColour; point?: boolean }) {
  return <svg {...metricInk(colour)} className={`h-2 shrink-0 ${point ? "w-6" : "w-3"}`}
    viewBox={`0 0 ${point ? 24 : 17} 8`} preserveAspectRatio="none" aria-hidden>
    <line x1="1" x2="16" y1="4" y2="4" {...trendStroke(colour)} />
    {point && <TrendPoint colour={colour} x={21} y={4} aspect={2} />}
  </svg>
}

/** Draw the same marker for an isolated reading and its legend swatch. */
function TrendPoint({ colour, x, y, aspect = 1 }: { colour: MetricColour; x: number; y: number; aspect?: number }) {
  return <path data-trend-point="" d={trendMarker(colour)} transform={`translate(${x} ${y}) scale(1 ${aspect})`}
    fill="none" stroke="currentColor" strokeWidth={colour.dash ? 1.5 : 4} strokeLinecap="round" vectorEffect="non-scaling-stroke" />
}

/** Share colour, fixed scales and gaps between sparklines and interactive history. */
export function Trend({ lines, label, range, positions, height = "h-8", read }: {
  lines: readonly TrendLine[]
  label: string
  range?: Range
  positions?: readonly number[]
  height?: string
  read?: (index: number) => string
}) {
  const [cursor, setCursor] = useState<number>()
  const count = positions?.length ?? lines[0]?.values.length ?? 0
  const interactive = !!read && count > 0
  const active = cursor === undefined ? undefined : Math.min(cursor, count - 1)
  const position = (index: number) => positions?.[index] ?? index / Math.max(1, count - 1)
  const move = (event: PointerEvent<SVGSVGElement>) => {
    const box = event.currentTarget.getBoundingClientRect()
    const x = ((event.clientX - box.left) / box.width * 300 - 3) / 294
    let nearest = 0
    for (let i = 1; i < count; i++) if (Math.abs(position(i) - x) < Math.abs(position(nearest) - x)) nearest = i
    setCursor(nearest)
  }
  const key = (event: KeyboardEvent<SVGSVGElement>) => {
    if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)) return
    event.preventDefault()
    const current = active ?? 0
    const next = { ArrowLeft: current - 1, ArrowRight: current + 1, Home: 0, End: count - 1 }[event.key]!
    setCursor(Math.min(count - 1, Math.max(0, next)))
  }
  return (
    <div className="min-w-0">
      <svg role="img" aria-label={label} viewBox="0 0 300 48" preserveAspectRatio="none"
        className={`block w-full rounded border bg-muted/25 focus-visible:outline-2 focus-visible:outline-ring ${height}`}
        tabIndex={interactive ? 0 : undefined} onPointerMove={interactive ? move : undefined}
        onPointerDown={interactive ? (event) => {
          move(event)
          if (event.pointerType === "touch") event.currentTarget.focus({ preventScroll: true })
        } : undefined}
        onFocus={(event) => {
          if (interactive && event.currentTarget.matches(":focus-visible")) setCursor((prior) => prior ?? 0)
        }} onBlur={() => setCursor(undefined)}
        onPointerLeave={(event) => {
          if (event.pointerType === "mouse" && !event.currentTarget.matches(":focus")) setCursor(undefined)
        }} onKeyDown={interactive ? key : undefined}>
        <desc>Time runs from left to right. Missing readings leave breaks.{read && " Use the arrow keys to read values."}</desc>
        {lines.map(({ values, label: name, colour = {}, fill }) => (
          <g key={name} {...metricInk(colour)}>
            {trendPaths(values, range, positions).map((path, i) => {
              const points = path.replace(/[ML]/g, "").replace(/ h0$/, "").split(" ")
              if (points.length === 2) return <TrendPoint key={i} colour={colour} x={Number(points[0])} y={Number(points[1])} />
              return (
                <g key={i}>
                  {fill && <polygon points={`${points.join(" ")} ${points.at(-2)} 44 ${points[0]} 44`} fill="currentColor" opacity="0.14" />}
                  <path d={path} fill="none" {...trendStroke(colour)} vectorEffect="non-scaling-stroke" />
                </g>
              )
            })}
          </g>
        ))}
        {active !== undefined && active >= 0 && count > 0 && <line x1={3 + position(active) * 294} x2={3 + position(active) * 294}
          y1="2" y2="46" stroke="var(--muted-foreground)" strokeWidth="1" vectorEffect="non-scaling-stroke" />}
      </svg>
      {read && <div className="min-h-4 text-xs text-muted-foreground wrap-anywhere" aria-live="polite">{active !== undefined && active >= 0 && count > 0 && read(active)}</div>}
    </div>
  )
}
