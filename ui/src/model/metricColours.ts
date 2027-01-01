const PALETTE_SIZE = 6
const SERIES_PATTERNS = [
  { dash: undefined, marker: "M0 0 h0" },
  { dash: "5 3", marker: "M-2.5 0 L0 -1.1 L2.5 0 L0 1.1 Z" },
  { dash: "1 3", marker: "M-2.5 0 H2.5 M0 -1.4 V1.4" },
  { dash: "6 3 1 3", marker: "M-2.5 -1.2 L2.5 1.2 M-2.5 1.2 L2.5 -1.2" },
] as const

export type MetricColour = { kind?: string; computer?: number; dash?: typeof SERIES_PATTERNS[number]["dash"] }
export const SERIES_STYLE_COUNT = PALETTE_SIZE * SERIES_PATTERNS.length

/** Cycle through every colour with each dash pattern before repeating a style. */
export function seriesColour(index: number, disk = false): MetricColour {
  const { dash } = SERIES_PATTERNS[Math.floor(index / PALETTE_SIZE) % SERIES_PATTERNS.length]!
  return disk ? { kind: `disk-${index % PALETTE_SIZE}`, dash } : { computer: index % PALETTE_SIZE, dash }
}

/** Use the published disk ordinal on both resource pages. */
export const diskColour = (index: number) => seriesColour(index, true)

/** Give dashed strokes their full gap width in the plot and legend. */
export const trendStroke = ({ dash }: MetricColour) => ({
  stroke: "currentColor", strokeWidth: 2, strokeLinecap: dash ? "butt" as const : "round" as const, strokeDasharray: dash,
})

/** Each dash cycle has its own marker for readings with no neighbouring point. */
export function trendMarker({ dash }: MetricColour) {
  return SERIES_PATTERNS.find((pattern) => pattern.dash === dash)!.marker
}

/** Set theme-aware ink on either a drawing or its text label. */
export const metricInk = (colour: MetricColour) => ({
  "data-kind": colour.kind,
  "data-computer-colour": colour.computer,
  style: { color: colour.computer === undefined ? "var(--kind-ink, var(--metric-neutral))" : "var(--computer-ink)" },
})
