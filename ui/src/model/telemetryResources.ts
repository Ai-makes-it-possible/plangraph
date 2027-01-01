import type { AgentsFile, Disk } from "@/data/agents"
import type { readResourceHistory } from "@/data/resourceHistory"
import { DAY, FIVE_MINUTES, utcDayWords, type Chart, type DriveForecast, type Series, type TelemetryRange } from "@/data/telemetry"
import { compactStorage } from "@/lib/format"

type History = ReturnType<typeof readResourceHistory>

/** Read the zero-based disk ordinal from either form of the published label. */
export function diskOrdinal(series: Series) {
  const label = series.label ?? ""
  const prefix = `${series.computer} · `
  const match = /^Disk ([1-9]\d*)$/.exec(label.startsWith(prefix) ? label.slice(prefix.length) : label)
  const ordinal = Number(match?.[1])
  return Number.isSafeInteger(ordinal) ? ordinal - 1 : undefined
}

/** Resolve disk metadata from the matching agents publication by computer and ordinal. */
export function diskDetails(agents: AgentsFile | undefined, history: History | undefined, series: Series) {
  const slot = diskOrdinal(series)
  if (slot === undefined || !series.computer) return {}
  const hosts = agents?.hosts.filter(({ host }) => host === series.computer)
  const published = hosts?.length === 1 ? hosts[0]?.disks?.find(({ index }) => index === slot) : undefined
  const drive = history?.hosts.find(({ host }) => host === series.computer)?.disks.find(({ index }) => index === slot)
  const named = published && published.name !== "[redacted]" && hosts?.[0]?.disks?.filter(({ name }) => name === published.name).length === 1
    ? published : undefined
  const sameRelease = !drive || !history?.generated || !agents?.generatedAt || history.generated === agents.generatedAt
  const matching = sameRelease ? named : undefined
  return { name: matching?.name, capacity: matching?.totalGb || undefined, freeGb: matching?.freeGb, limitGb: matching?.limitGb,
    insideLinux: !!(matching?.backingDrive || matching?.backingUnknown) }
}

/** Free space the filesystem and its Windows backing can both accommodate. */
export function driveFree(disk: Disk) {
  return disk.backingDrive || disk.backingUnknown ? disk.usableFreeGb : disk.freeGb
}

/** Express the profile reserve on the usable-free scale while preserving headroom above it. */
export function driveReserve(disk: Disk) {
  const { backingDrive, freeGb, limitGb, usableFreeGb } = disk
  if (!backingDrive || limitGb === null || freeGb === null || usableFreeGb === null || usableFreeGb >= freeGb) return limitGb
  const reserve = usableFreeGb - (freeGb - limitGb)
  // A decimal reading at the zero boundary can leave a floating-point remainder.
  return reserve > Number.EPSILON * freeGb ? reserve : 0
}

/** Lay out used space from the left, available space from the right and the reserve boundary. */
export function driveLayout(disk: Disk) {
  const { usedGb, freeGb, totalGb } = disk
  if (usedGb === null || freeGb === null || totalGb === null || totalGb <= 0) return null
  const percentage = (amount: number) => Math.min(100, Math.max(0, amount / totalGb * 100))
  const used = percentage(usedGb)
  const reserve = driveReserve(disk)
  return { used, free: Math.min(100 - used, percentage(driveFree(disk) ?? 0)), mark: reserve ? percentage(totalGb - reserve) : null }
}

/** Name a reached reserve on its own scale or the separately forecast backing drive. */
export function driveReached(disk: Disk, forecast?: DriveForecast) {
  const free = driveFree(disk) ?? disk.freeGb
  const reserve = driveReserve(disk)
  if (free === null) return null
  if (free <= (reserve ?? 0)) return reserve ? "Keep-free mark reached" : "Full"
  if (forecast?.status !== "reached") return null
  if (forecast.full) return "Full"
  return disk.backingDrive ? `Keep-free mark reached on Windows drive ${disk.backingDrive}` : "Keep-free mark reached"
}

/** Give each absent estimate its own explanation when the drive has a reading. */
export function driveForecastText(disk: Disk, forecast?: DriveForecast) {
  if (disk.freeGb === null) return null
  const reached = driveReached(disk, forecast)
  if (reached) return reached
  switch (forecast?.status) {
    case "date":
      if (forecast.at !== null) return forecast.full
        ? `Full on about ${utcDayWords(forecast.at)}` : `Reaches the limit about ${utcDayWords(forecast.at)}`
      break
    case "short_history": return "Less than three days of history"
    case "not_filling": return "Not filling"
    case "beyond_year": return forecast.full ? "Full in more than a year" : "Estimated limit is more than 365 days away"
    case "unknown_backing": return unknownBacking(disk) ?? "Windows limit date not measured"
  }
  return unknownBacking(disk) ?? (disk.limitGb === null ? null : "Limit date not measured")
}

/** Distinguish a missing Windows reading from a disk whose Windows drive is unknown. */
export function unknownBacking(disk: Disk) {
  if (disk.backingDrive && disk.usableFreeGb === null) return `Windows drive ${disk.backingDrive} free space not measured`
  return disk.backingUnknown ? "Space on its Windows drive not known" : null
}

/** Use the same localized storage reading in the drive card and chart details. */
export function driveAmount(value: number | null | undefined, format: (n: number) => string, missing = "not measured") {
  return value == null ? missing : compactStorage(value, null, format)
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
      // Match the daily publisher's label so a disk keeps its identity across ranges.
      const tracks = id === "disk" ? disks.map(({ index, values }) => ({ label: `${host} · Disk ${index + 1}`, values }))
        : [{ label: null, values: id === "cpu" ? cpu : memory }]
      return tracks.map(({ label, values }) => ({
        label, computer: host, project: null, model: null,
        values: values.flatMap((value, index) => value === null ? [] :
          [{ at: bounds.from + index * FIVE_MINUTES, value, samples: 1, until: null }]),
      }))
    })
    const through = Math.max(...series.flatMap(({ values }) => values.map(({ at }) => at)), -Infinity)
    return { ...chart, bounds, series, step: FIVE_MINUTES, source: "Resource history",
      through: Number.isFinite(through) ? through : null,
      missing: "Five-minute readings. Missing contacts leave gaps." }
  })
}
