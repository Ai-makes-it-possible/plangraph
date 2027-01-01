import { useEffect, useMemo, useState } from "react"
import type { AgentsFile } from "@/data/agents"
import { projectName, type GroupsFile } from "@/data/groups"
import { loadFile, type Loaded } from "@/data/load"
import { DAY, readTelemetry } from "@/data/telemetry"
import { useNow } from "@/lib/useNow"
import { useFormats } from "@/lib/locale"
import { usePageOptions } from "@/lib/usePageOptions"
import { pageRange, SPANS, telemetryView, utcInput, type Track } from "@/model/telemetryView"
import { Note } from "@/shell/Note"
import { PageTitle } from "@/shell/PageTitle"
import { diskDetails, historyRange, resourceCharts } from "@/model/telemetryResources"
import { useResourceHistory } from "@/data/resourceHistory"
import { hasPicture, TelemetryCard } from "./TelemetryCard"
import { TelemetryDates, TelemetryFilters, TelemetrySpans } from "./TelemetryControls"
import { TelemetryDrives } from "./TelemetryDrives"

/** Fetch the release's bounded telemetry only on entry to this route. */
export function TelemetryPage({ groups, agents }: { groups: GroupsFile; agents?: AgentsFile }) {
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
  const selected = data && pageRange(data.charts, data.today, span, from, to)
  const wantsHistory = !!(selected && (span === "1" || (span === "own" && selected.to > selected.from && selected.to - selected.from <= DAY &&
    selected.to > data.today - DAY && selected.from < data.today + DAY)))
  const historyFile = useResourceHistory(wantsHistory)
  const history = historyFile?.ok ? historyFile.data : undefined
  const measured = useMemo(() => {
    if (!data) return null
    const bounds = historyRange(history)
    const range = span === "1" && bounds && bounds.to > data.today ? bounds : pageRange(data.charts, data.today, span, from, to)
    const charts = resourceCharts(data.charts, history, range, wantsHistory && !!historyFile)
    const view = telemetryView(charts, { project, computer, model }, grouping, range, data.today,
      (series) => diskDetails(agents, history, series), data.charts, agents?.hosts.map(({ host }) => host))
    return { range, view }
  }, [data, project, computer, model, grouping, span, from, to, wantsHistory, history, historyFile, agents])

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
      <TelemetryDrives agents={agents} forecasts={data?.driveForecasts} now={now / 1000} />
      {data && measured && (
        <>
          {!(measured.range.from < measured.range.to) ? <p className="text-sm text-warn">Enter a start and an end after it.</p> : (
            <>
              {measured.view.sections.map(([name, cards]) => {
                const ordered = cards.filter(({ chart }) => chart.id !== "disk").concat(cards.filter(({ chart }) => chart.id === "disk"))
                const compact = ordered.filter((entry) => !hasPicture(entry))
                const plotted = ordered.filter(hasPicture)
                const render = (entry: typeof cards[number]) => {
                  const key = (id: Track["id"]) => JSON.stringify([entry.chart.id, id])
                  return <TelemetryCard key={entry.chart.id} {...{ entry, now, grouping }} range={measured.range} today={data.today}
                    publishedAt={data.generatedAt} shown={(id) => !hidden[key(id)]}
                    toggle={(id) => setHidden((prior) => ({ ...prior, [key(id)]: !prior[key(id)] }))} />
                }
                return (
                  <section key={name} className="grid min-w-0 gap-2">
                    {grouping !== "kind" && <h2 className="text-base font-semibold wrap-anywhere">
                      {grouping === "computer" ? name || "All computers" : name ? projectName(groups, name) : "Not per project"}
                    </h2>}
                    {compact.length > 0 && <div className="grid min-w-0 items-start gap-3 min-[700px]:grid-cols-3">{compact.map(render)}</div>}
                    {plotted.length > 0 && <div className="grid min-w-0 gap-3 min-[1100px]:grid-cols-2">{plotted.map(render)}</div>}
                  </section>
                )
              })}
              {!!measured.view.empty.length && (
                <details className="rounded-xl border bg-card">
                  <summary className="disclosure min-h-10 cursor-pointer px-3 py-2 text-sm font-medium text-warn">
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
