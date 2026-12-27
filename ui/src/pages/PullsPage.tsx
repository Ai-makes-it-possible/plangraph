import { PageTitle } from "@/shell/PageTitle"
import { useMemo } from "react"
import { projectName, type GroupsFile } from "@/data/groups"
import type { Loaded } from "@/data/load"
import type { Item } from "@/data/plan"
import type { PullRequest, PullsFile } from "@/data/pulls"
import { secondsSince } from "@/lib/format"
import { useFormats } from "@/lib/locale"
import { hrefOf } from "@/lib/route"
import { useNow } from "@/lib/useNow"
import { indexItems, type ItemIndex } from "@/model/details"
import { jumpTo } from "@/model/jump"
import { groupPulls, reasonText, warningText } from "@/model/pulls"
import { Note } from "@/shell/Note"
import { ProjectMark } from "./ProjectMark"

const LINK = "rounded-lg outline-none focus-visible:ring-[3px] focus-visible:ring-ring"

interface Context {
  index: ItemIndex
  groups: GroupsFile
  now: number
}

export function PullsPage({ pulls, items, groups }: { pulls: Loaded<PullsFile> | undefined; items: Item[]; groups: GroupsFile }) {
  const { number } = useFormats()
  const now = useNow()
  const index = useMemo(() => indexItems(items), [items])
  const grouped = useMemo(() => (pulls?.ok ? groupPulls(pulls.data.pullRequests) : []), [pulls])

  if (!pulls?.ok) {
    return (
      <div className="mx-auto grid max-w-5xl gap-4 p-3 sm:p-4">
        <PageTitle>Pull requests</PageTitle>
        <Note>{!pulls ? "Loading pull requests…" : pulls.reason === "missing" ? "No data about pull requests yet." : "pull-requests.json could not be read."}</Note>
      </div>
    )
  }
  const { error, lastGoodAt, unreadable, warnings } = pulls.data
  // Without a list that was once complete, or with rows that cannot be read, none is not zero.
  const unknown = (error !== null && lastGoodAt === null) || unreadable > 0
  return (
    <div className="mx-auto flex max-w-5xl flex-col gap-4 p-3 sm:p-4">
      <PageTitle>Pull requests</PageTitle>
      <DataTime file={pulls.data} now={now} />
      {unreadable > 0 && <p className="text-sm text-warn">{number(unreadable)} entries of pull-requests.json could not be read and are not shown.</p>}
      {warnings.map((warning, i) => (
        <p key={i} data-testid="pull-warning" className="text-sm text-warn [overflow-wrap:anywhere]">
          {warningText(warning)}
        </p>
      ))}
      {!grouped.length && <Note>{unknown ? "How many pull requests are open is not known." : "No open pull request."}</Note>}
      {grouped.map((group) => (
        <section key={group.waitsFor} className="rounded-xl border bg-card">
          <h2 className="border-b px-3 py-2 text-sm font-bold">
            {group.title} <span className="font-normal text-muted-foreground">({number(group.pulls.length)})</span>
          </h2>
          <ul className="divide-y">
            {group.pulls.map((pull) => (
              <Row key={pull.number} pull={pull} index={index} groups={groups} now={now} />
            ))}
          </ul>
        </section>
      ))}
    </div>
  )
}

function DataTime({ file, now }: { file: PullsFile; now: number }) {
  const { date, duration } = useFormats()
  const stamp = file.error === null ? file.generatedAt : file.lastGoodAt
  const age = secondsSince(stamp, now)
  if (file.error === null) {
    return <p className="text-xs text-muted-foreground">{age === null ? "Time of this data unknown." : `List as of ${duration(age)} ago.`}</p>
  }
  const at = date(stamp)
  return (
    <p className="text-sm text-warn">
      The list could not be updated:{" "}
      {at === null ? "the time of an older list is unknown." : `it is from ${at} UTC${age === null ? "" : ` (${duration(age)} ago)`}.`}
    </p>
  )
}

function Row({ pull, index, groups, now }: { pull: PullRequest } & Context) {
  const { duration } = useFormats()
  const age = secondsSince(pull.openedAt, now)
  const title = (
    <>
      <span className="text-muted-foreground">#{pull.number}</span> {pull.title}
    </>
  )
  const text = "text-sm font-medium [overflow-wrap:anywhere]"
  return (
    <li data-testid="pull-row" className="flex flex-col gap-1 px-3 py-2">
      {pull.url ? (
        <a href={pull.url} target="_blank" rel="noreferrer" className={`${LINK} ${text} flex min-h-10 items-center underline-offset-4 hover:underline`}>
          <span className="line-clamp-3">{title}</span>
        </a>
      ) : (
        <p className={text}>{title}</p>
      )}
      <p className="text-xs [overflow-wrap:anywhere]">
        <span className="font-medium">{reasonText(pull)}</span>
        <span className="text-muted-foreground"> · {age === null ? "age unknown" : `open for ${duration(age)}`}</span>
      </p>
      {(pull.items.length > 0 || pull.itemsIncomplete) && (
        <ul className="flex flex-wrap gap-2">
          {pull.items.map((key) => {
            const item = index.byKey.get(key)
            return (
              <li key={key} className="max-w-full min-w-0">
                {item ? (
                  <a
                    href={hrefOf(jumpTo(item, groups, { page: "pulls" }))}
                    title={item.title}
                    className={`${LINK} flex min-h-10 items-center gap-1.5 border px-2.5 text-xs hover:bg-muted/60`}
                  >
                    <ProjectMark project={item.project} />
                    <span className="truncate">
                      {projectName(groups, item.project)} · <span className="font-mono">{item.id}</span>
                    </span>
                  </a>
                ) : (
                  <span className="flex min-h-10 items-center rounded-lg border border-dashed px-2.5 text-xs [overflow-wrap:anywhere]">{key}</span>
                )}
              </li>
            )
          })}
          {pull.itemsIncomplete && <li className="flex min-h-10 items-center text-xs text-warn">Not all items could be read.</li>}
        </ul>
      )}
    </li>
  )
}
