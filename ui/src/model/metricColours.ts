export type MetricColour = { kind?: string; computer?: number; dashed?: boolean }

/** Use the same disk palette across pages and distinguish repeats by a dashed line. */
export const diskColour = (index: number): MetricColour => ({ kind: `disk-${index % 6}`, dashed: index >= 6 })

/** Colour positions come from the whole data set, before filtering. */
export function computerColours(names: readonly string[]) {
  return new Map([...new Set(names)].sort().map((name, index) => [name, { computer: index % 6, dashed: index >= 6 }]))
}

/** Set theme-aware ink on either a drawing or its text label. */
export const metricInk = (colour: MetricColour) => ({
  "data-kind": colour.kind,
  "data-computer-colour": colour.computer,
  style: { color: colour.computer === undefined ? "var(--kind-ink, var(--foreground))" : "var(--computer-ink)" },
})
