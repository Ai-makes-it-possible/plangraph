import { Button } from "@/components/ui/button"
import { DIMENSIONS, options, type Chart, type Filters, type TelemetryRange } from "@/data/telemetry"
import { FILTER_NAMES, SPANS, utcInput, type TelemetryGroup } from "@/model/telemetryView"

const field = "h-10 min-w-0 max-w-full rounded-md border bg-card px-2 text-sm"

/** Select a published span or enter a custom UTC range. */
export function TelemetrySpans({ value, select }: { value: string; select: (value: string) => void }) {
  return (
    <div role="group" aria-label="Time range" className="inline-flex w-fit divide-x rounded-lg border bg-card">
      {SPANS.map(([id, label]) => (
        <Button key={id} className="h-10 rounded-none first:rounded-l-lg last:rounded-r-lg aria-pressed:bg-muted"
          variant="ghost" aria-pressed={id === value} onClick={() => select(id)}>{label}</Button>
      ))}
    </div>
  )
}

/** Share UTC date and time fields with the export dialog. */
export function TelemetryDates({ from, to, change, bounds }: {
  from: string; to: string; change: (change: { from: string } | { to: string }) => void; bounds?: TelemetryRange
}) {
  return (
    <div className="flex flex-wrap gap-2">
      {([["from", "From (UTC)", from], ["to", "To (UTC)", to]] as const).map(([key, label, value]) => (
        <label key={key} className="grid min-w-0 max-w-full gap-1 text-xs font-medium">
          {label}
          <input type="datetime-local" value={value} min={bounds && utcInput(bounds.from)} max={bounds && utcInput(bounds.to)}
            className={field} onChange={(event) => change(key === "from" ? { from: event.target.value } : { to: event.target.value })} />
        </label>
      ))}
    </div>
  )
}

/** Show published dimensions and keep active address filters clearable. */
export function TelemetryFilters({ charts, grouping, filters, select }: {
  charts: Chart[]; grouping: TelemetryGroup; filters: Filters; select: (change: Record<string, string | null>) => void
}) {
  return (
    <div className="flex flex-wrap items-end gap-2">
      <Picker label="Group by" value={grouping} choices={[["kind", "Kind"], ["computer", "Computer"], ["project", "Project"]]}
        select={(value) => select({ group: value })} />
      {DIMENSIONS.map((key) => {
        const available = options(charts, key)
        const selected = filters[key]
        if (!available.length && !selected) return null
        const choices = selected && !available.includes(selected) ? [selected, ...available] : available
        return <Picker key={key} label={FILTER_NAMES[key]} value={selected}
          choices={[["", "All"], ...choices.map((value) => [value, value] as const)]} select={(value) => select({ [key]: value || null })} />
      })}
    </div>
  )
}

/** Keep a filter usable with keyboard and touch at narrow widths. */
function Picker({ label, value, choices, select }: {
  label: string; value: string; choices: readonly (readonly [string, string])[]; select: (value: string) => void
}) {
  return (
    <label className="grid min-w-0 max-w-full gap-1 text-xs font-medium min-[700px]:flex min-[700px]:items-center min-[700px]:gap-2">
      {label}
      <select className={field} value={value} onChange={(event) => select(event.target.value)}>
        {choices.map(([id, name]) => <option key={id} value={id}>{name}</option>)}
      </select>
    </label>
  )
}
