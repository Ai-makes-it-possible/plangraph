import { useEffect, useMemo, useState } from "react"
import { projectName, type GroupsFile } from "@/data/groups"
import { loadFile, type Loaded } from "@/data/load"
import { readTelemetry } from "@/data/telemetry"
import { useNow } from "@/lib/useNow"
import { useFormats } from "@/lib/locale"
import { usePageOptions } from "@/lib/usePageOptions"
import { pageRange, SPANS, telemetryView, utcInput } from "@/model/telemetryView"
import { Note } from "@/shell/Note"
import { PageTitle } from "@/shell/PageTitle"
import { TelemetryCard } from "./TelemetryCard"
import { TelemetryDates, TelemetryFilters, TelemetrySpans } from "./TelemetryControls"

/** Fetch the release's bounded telemetry only on entry to this route. */
export function TelemetryPage({ groups }: { groups: GroupsFile }) {
  const [file, setFile] = useState<Loaded<ReturnType<typeof readTelemetry>>>()
  const [hidden, setHidden] = useState<Record<string, boolean>>({})
  const { options, setOptions } = usePageOptions()
  const { number } = useFormats()
  const now = useNow()
  useEffect(() => { void loadFile("./telemetry.json", readTelemetry).then(setFile) }, [])
  const span = SPANS.find(([id]) => id === options.get("range"))?.[0] ?? "7"
  const by = options.get("group")
  const grouping = by === "computer" || by === "project" ? by : "kind"
  const project = options.get("project") ?? ""
  const computer = options.get("computer") ?? ""
  const model = options.get("model") ?? ""
  const from = options.get("from") ?? undefined
  const to = options.get("to") ?? undefined
  const data = file?.ok ? file.data : null
  const measured = useMemo(() => {
    if (!data) return null
    const range = pageRange(data.charts, data.today, span, from, to)
    const view = telemetryView(data.charts, { project, computer, model }, grouping, range, data.today)
    return { range, view }
  }, [data, project, computer, model, grouping, span, from, to])

  return (
    <div className="mx-auto grid w-full max-w-7xl gap-3 p-3 sm:p-4">
      <PageTitle controls={<TelemetrySpans value={span} select={(value) => setOptions({ range: value })} />}>Telemetry</PageTitle>
      {!file && <Note>Loading telemetry…</Note>}
      {file && !file.ok && <Note>Telemetry is not measured yet. The publication could not be read.</Note>}
      {span === "own" && measured && <TelemetryDates from={from ?? utcInput(measured.range.from)}
        to={to ?? utcInput(measured.range.to)} change={setOptions} />}
      {(data || project || computer || model) && (
        <TelemetryFilters charts={data?.charts ?? []} grouping={grouping} filters={{ project, computer, model }} select={setOptions} />
      )}
      {data && measured && (
        <>
          {!(measured.range.from < measured.range.to) ? <p className="text-sm text-warn">Enter a start and an end after it.</p> : (
            <>
              {measured.view.sections.map(([name, cards]) => (
                <section key={name} className="grid min-w-0 gap-2">
                  {grouping !== "kind" && <h2 className="text-base font-semibold wrap-anywhere">
                    {grouping === "computer" ? name || "All computers" : name ? projectName(groups, name) : "Not per project"}
                  </h2>}
                  <div className="grid min-w-0 items-start gap-3 min-[1100px]:grid-cols-2">
                    {cards.map((entry) => {
                      const key = (id: number) => JSON.stringify([entry.chart.id, id])
                      return <TelemetryCard key={entry.chart.id} {...{ entry, now }} range={measured.range} today={data.today}
                        shown={(id) => !hidden[key(id)]} toggle={(id) => setHidden((prior) => ({ ...prior, [key(id)]: !prior[key(id)] }))} />
                    })}
                  </div>
                </section>
              ))}
              {!!measured.view.empty.length && (
                <details className="rounded-xl border bg-card">
                  <summary className="min-h-10 cursor-pointer px-3 py-2 text-sm font-medium text-warn">
                    {number(measured.view.empty.length)} {measured.view.empty.length === 1 ? "chart" : "charts"} without data
                  </summary>
                  <div className="divide-y border-t">
                    {measured.view.empty.map(({ chart, reason }) => (
                      <section key={chart.id} aria-label={chart.title} className="px-3 py-2 text-sm">
                        <h2 className="font-medium">{chart.title}</h2>
                        <p className="text-muted-foreground">{reason}</p>
                      </section>
                    ))}
                  </div>
                </details>
              )}
            </>
          )}
        </>
      )}
    </div>
  )
}
