import type { AgentsFile } from "@/data/agents"
import type { readResourceHistory } from "@/data/resourceHistory"
import { DAY, FIVE_MINUTES, type Chart, type Series, type TelemetryRange } from "@/data/telemetry"

type History = ReturnType<typeof readResourceHistory>

/** Resolve only the exact computer and the published disk ordinal. */
export function diskDetails(agents: AgentsFile | undefined, history: History | undefined, series: Series) {
  const label = series.label ?? ""
  const prefix = `${series.computer} · `
  const match = /^Disk ([1-9]\d*)$/.exec(label.startsWith(prefix) ? label.slice(prefix.length) : label)
  const slot = match ? Number(match[1]) - 1 : undefined
  if (slot === undefined || !series.computer) return {}
  const hosts = agents?.hosts.filter(({ host }) => host === series.computer)
  const published = hosts?.length === 1 ? hosts[0]?.disks?.find(({ index }) => index === slot) : undefined
  const drive = history?.hosts.find(({ host }) => host === series.computer)?.disks.find(({ index }) => index === slot)
  const named = published && published.name !== "[redacted]" && hosts?.[0]?.disks?.filter(({ name }) => name === published.name).length === 1
    ? published : undefined
  const sameRelease = !drive || !history?.generated || !agents?.generatedAt || history.generated === agents.generatedAt
  const matching = drive?.name ? drive.name === named?.name ? named : undefined : sameRelease ? named : undefined
  return { slot, name: drive?.name ?? matching?.name, capacity: drive?.totalGb ?? (matching?.totalGb || undefined) }
}

/** The release publishes one bounded UTC day in five-minute slots. */
export function historyRange(history: History | undefined): TelemetryRange | undefined {
  if (!history || history.reason || history.start === null || history.step !== FIVE_MINUTES) return
  return { from: history.start, to: history.start + DAY }
}

/** Use the same named observations as Now when the whole selection is covered. */
export function resourceCharts(charts: Chart[], history: History | undefined, range: TelemetryRange, wanted: boolean) {
  if (!wanted) return charts
  const bounds = historyRange(history)
  const covered = history && bounds && range.from >= bounds.from && range.to <= bounds.to
  return charts.map((chart): Chart => {
    const id = chart.id
    if (id !== "cpu" && id !== "memory" && id !== "disk") return chart
    if (!covered) return { ...chart, reason: chart.reason ?? "Five-minute history unavailable for this range. Showing daily readings." }
    const series: Series[] = history.hosts.flatMap(({ host, cpu, memory, disks }) => {
      if (!host) return []
      const tracks = id === "disk" ? disks.map(({ index, values }) => ({ label: `Disk ${index + 1}`, values }))
        : [{ label: null, values: id === "cpu" ? cpu : memory }]
      return tracks.map(({ label, values }) => ({
        label, computer: host, project: null, model: null,
        values: values.flatMap((value, index) => value === null ? [] :
          [{ at: bounds.from + index * FIVE_MINUTES, value, samples: 1, until: null }]),
      }))
    })
    const through = Math.max(...series.flatMap(({ values }) => values.map(({ at }) => at)), -Infinity)
    return { ...chart, bounds, series, step: FIVE_MINUTES, source: "Resource history",
      through: Number.isFinite(through) ? through : null, reason: null,
      missing: "Five-minute readings. Missing contacts leave gaps." }
  })
}
