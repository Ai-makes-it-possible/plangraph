import { ProgressBar } from "@/components/Progress"
import { Badge } from "@/components/ui/badge"
import type { HostHistory } from "@/data/resourceHistory"
import type { GroupsFile } from "@/data/groups"
import { useFormats } from "@/lib/locale"
import type { AgentGroup } from "@/model/agentSummary"
import type { HostCard } from "@/model/now"
import { NowAgents } from "./NowAgents"
import { hostMetrics, ResourceExtents, ResourceHistory } from "./ResourceHistory"

/** Give the latest use and history first, keeping failures visible above the disclosures. */
export function NowHost({ card, age, contact, groups, history, grouping }: {
  card: HostCard; age: number | null; contact: number | null; groups: GroupsFile
  history?: HostHistory; grouping: AgentGroup
}) {
  const formats = useFormats()
  const { duration, number, plural } = formats
  const { metrics, summary } = hostMetrics(card, history, formats)
  const unreadDisks = card.disks?.filter(({ usedGb, freeGb, totalGb }) => usedGb === null || freeGb === null || totalGb === null) ?? []
  const warnings = card.failed.length + unreadDisks.length
  return (
    <section data-testid="host-card" className="min-w-0 rounded-xl border bg-card">
      <div className="flex min-h-10 items-center gap-2 px-3 pt-1">
        <h2 className="min-w-0 flex-1 truncate text-base font-semibold" title={card.host}>{card.host}</h2>
        {card.readable ? (
          <Badge variant="outline">{plural(card.runs.length, "agent")}</Badge>
        ) : <Badge variant="destructive">not read</Badge>}
      </div>
      <ResourceHistory metrics={metrics} />
      {(card.limit || card.reason || card.partial || warnings > 0) && (
        <p className="border-t px-3 py-2 text-xs font-medium text-warn wrap-anywhere">
          {[card.limit, card.reason, card.partial && "Agent list incomplete.", card.failed[0] && `Not read: ${card.failed[0].source}. ${card.failed[0].reason}`,
            card.failed.length > 1 && `and ${number(card.failed.length - 1)} more ${card.failed.length === 2 ? "source" : "sources"}`,
            unreadDisks.length > 0 && `${plural(unreadDisks.length, "disk")} not read`].filter(Boolean).join(" · ")}
        </p>
      )}
      {(card.readable || card.runs.length > 0) &&
        <NowAgents runs={card.runs} readable={card.readable} {...{ grouping, groups }} />}
      <details className="border-t" data-testid="host-details">
        <summary className="disclosure min-h-10 cursor-pointer px-3 py-2 text-sm font-medium focus-visible:outline-2 focus-visible:outline-ring">
          Details {warnings > 0 && <span className="ml-1 text-xs text-warn">{plural(warnings, "warning")}</span>}
        </summary>
        <div className="grid gap-2 border-t px-3 py-2 text-xs text-muted-foreground wrap-anywhere">
          {summary.length > 0 && (
            <ul className="grid gap-1" aria-label="Machine totals">
              {summary.map(({ label, text, share }) => (
                <li key={label} className={label === "Places" ? "flex flex-wrap items-center gap-x-2" : undefined}>
                  <span>{label} {text}</span>
                  {label === "Places" && share !== null && <div className="flex w-20">
                    <ProgressBar label="Places used of what is allowed" value={Math.round(share * 100)} text={text}>
                      <div className="bg-state-claimed" style={{ width: `${share * 100}%` }} />
                    </ProgressBar>
                  </div>}
                </li>
              ))}
            </ul>
          )}
          {!!card.disks?.length && (
            <div>
              <p>{plural(card.disks.length, "disk")}</p>
              <ul className="grid gap-1">
                {card.disks.map((disk) => (
                  <li key={disk.name} data-testid="disk-detail">
                    <span className="font-mono">{disk.name}</span> · {disk.text}{disk.watched && " · watched by admission"}
                  </li>
                ))}
              </ul>
            </div>
          )}
          <ResourceExtents metrics={metrics} />
          {age !== null ? <p>Last data {duration(age)} old</p> : !card.readable && <p>Age of its last data unknown</p>}
          {contact !== null && <p data-testid="last-contact">Last contact {duration(contact)} ago</p>}
          {card.failed.map((failure) => <p key={failure.source} className="text-warn">Not read: {failure.source}. {failure.reason}</p>)}
        </div>
      </details>
    </section>
  )
}
