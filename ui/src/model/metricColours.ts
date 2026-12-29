export type MetricColour = { kind?: string; computer?: number; dash?: string }
const PALETTE_SIZE = 6
const SERIES_DASHES = [undefined, "5 3", "1 3", "6 3 1 3"] as const

/** Use the same disk palette across pages and distinguish repeats by a dashed line. */
export const diskColour = (index: number): MetricColour => ({
  kind: `disk-${index % PALETTE_SIZE}`, dash: index >= PALETTE_SIZE ? SERIES_DASHES[1] : undefined,
})

/** Cycle through every colour with each dash pattern before repeating a style. */
export function seriesColour(index: number, disk: boolean): MetricColour {
  const dash = SERIES_DASHES[Math.floor(index / PALETTE_SIZE) % SERIES_DASHES.length]
  return disk ? { ...diskColour(index), dash } : { computer: index % PALETTE_SIZE, dash }
}

/** Set theme-aware ink on either a drawing or its text label. */
export const metricInk = (colour: MetricColour) => ({
  "data-kind": colour.kind,
  "data-computer-colour": colour.computer,
  style: { color: colour.computer === undefined ? "var(--kind-ink, var(--metric-neutral))" : "var(--computer-ink)" },
})
