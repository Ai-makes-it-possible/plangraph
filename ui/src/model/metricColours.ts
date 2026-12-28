export type MetricColour = { kind?: string; project?: number; computer?: number; dashed?: boolean }

/** Use the same disk palette across pages and distinguish repeats by a dashed line. */
export const diskColour = (index: number): MetricColour => ({ kind: `disk-${index % 6}`, dashed: index >= 6 })

/** Assign palette positions from the whole set of series names before filtering. */
export function seriesColours(names: readonly string[]) {
  return new Map([...new Set(names)].sort().map((name, index) => [name, { computer: index % 6, dashed: index >= 6 }]))
}

/** Set theme-aware ink on either a drawing or its text label. */
export const metricInk = (colour: MetricColour) => ({
  "data-kind": colour.kind,
  "data-project-colour": colour.project,
  "data-computer-colour": colour.computer,
  style: { color: colour.project !== undefined ? "var(--project)" : colour.computer === undefined ? "var(--kind-ink, var(--metric-neutral))" : "var(--computer-ink)" },
})
