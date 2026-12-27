import { useEffect, useState } from "react"
import { Trend } from "@/components/Trend"
import { loadFile, type Loaded } from "@/data/load"
import { observedRange, readResourceHistory, type HostHistory } from "@/data/resourceHistory"
import { useFormats } from "@/lib/locale"
import { diskColour, metricInk, type MetricColour } from "@/model/metricColours"
import { meters, type HostCard, type Meter } from "@/model/now"

type Metric = Meter & { colour: MetricColour; values: readonly (number | null)[]; disk?: boolean }

/** Refresh the optional history each time Now opens. */
export function useResourceHistory() {
  const [file, setFile] = useState<Loaded<ReturnType<typeof readResourceHistory>>>()
  useEffect(() => {
    void loadFile("./resource-history.json", readResourceHistory).then(setFile)
  }, [])
  return file
}

/** Use the published host disk order to join each disk to its history and allowance. */
export function hostMetrics(card: HostCard, history: HostHistory | undefined, number: ReturnType<typeof useFormats>["number"]) {
  const summary = card.resources ? meters(card.resources, card.load, card.failed, card.runs.filter((run) => run.byHand).length, number) : []
  const [cpu, memory, disk] = summary
  const metrics: Metric[] = [
    { label: "Processor load", text: card.load.cpu ?? "not measured", share: null, ...cpu, colour: { kind: "cpu" }, values: history?.cpu ?? [] },
    { label: "Memory used", text: card.load.ram ? `${card.load.ram} free` : "not measured", share: null, ...memory, colour: { kind: "memory" }, values: history?.memory ?? [] },
  ]
  metrics[0]!.label = "Processor load"
  metrics[1]!.label = "Memory used"
  if (!card.disks?.length) {
    metrics.push({ label: "Disk", text: card.load.disk ? `${card.load.disk} free` : "not measured", share: null, ...disk, colour: diskColour(0), values: [] })
  } else {
    const values = new Map(history?.disks.map(({ index, values }) => [index, values]))
    card.disks.forEach((drive, index) => {
      const { usedGb, totalGb, name } = drive
      const used = usedGb === null ? null : number(usedGb, Number.isInteger(usedGb) ? undefined : 1)
      const total = totalGb === null ? null : number(totalGb, Number.isInteger(totalGb) ? undefined : 1)
      const text = used === null ? "not read" : total === null ? `${used} GB used` : `${used} of ${total} GB`
      metrics.push({ label: name, text, disk: true, allowed: totalGb, share: usedGb !== null && totalGb ? Math.min(1, usedGb / totalGb) : null,
        colour: diskColour(index), values: values.get(index) ?? [] })
    })
  }
  return { metrics, summary }
}

/** A metric always has a label and value, with a capacity-based sparkline or a bar. */
export function ResourceHistory({ metrics }: { metrics: Metric[] }) {
  const count = Math.max(1, ...metrics.map(({ values }) => values.length))
  const history = metrics.some(({ values }) => values.some((value) => value !== null))
  return (
    <div data-testid="load" className="min-w-0 px-3 pb-1">
      {history && <p className="text-xs text-muted-foreground">Last 24 hours</p>}
      {metrics.map(({ label, text, compact, share, allowed, values, colour, disk }) => {
        const reading = observedRange(values)
        const value = compact?.replace("GB memory", "GB").replace("GB disk", "GB") ?? text
        return (
          <div key={label} data-testid={disk ? "disk" : undefined} className="grid min-h-10 grid-cols-[minmax(0,1fr)_minmax(0,1fr)] items-center gap-2 border-b py-1 last:border-b-0">
            <div className="min-w-0">
              <div className="flex min-w-0 items-center gap-1 text-xs font-medium" title={label}>
                <span {...metricInk(colour)} className={`h-0 w-3 shrink-0 border-t-2 border-current ${colour.dashed ? "border-dashed" : ""}`} aria-hidden />
                <span className="truncate">{label}</span>
              </div>
              <p className={`pl-4 text-xs tabular-nums wrap-anywhere ${share !== null && share >= 0.9 ? "font-semibold text-warn" : "text-muted-foreground"}`}>{value}</p>
            </div>
            {reading ? (
              <Trend label={label} lines={[{ label, values, colour, fill: true }]} range={[0, allowed ?? reading[2]]}
                positions={values.map((_, i) => i / Math.max(1, count - 1))} />
            ) : (
              <div role={share === null ? undefined : "progressbar"} aria-label={`${label} used of what is allowed`}
                aria-valuemin={0} aria-valuemax={100} aria-valuenow={share === null ? undefined : Math.round(share * 100)}
                className="h-1.5 overflow-hidden rounded-full bg-muted">
                <div {...metricInk(colour)} className="h-full bg-current" style={{ ...metricInk(colour).style, width: `${(share ?? 0) * 100}%` }} />
              </div>
            )}
          </div>
        )
      })}
    </div>
  )
}

/** Report the observed extent separately from the chart's capacity scale. */
export function ResourceExtents({ metrics }: { metrics: Metric[] }) {
  const { measure } = useFormats()
  return <ul className="grid gap-1">{metrics.map(({ label, values }) => {
    const range = observedRange(values)
    return values.length ? <li key={label}>{label} · {range
      ? `Lowest ${measure(range[0])} · Median ${measure(range[1])} · Highest ${measure(range[2])}`
      : "No readings"}</li> : null
  })}</ul>
}
