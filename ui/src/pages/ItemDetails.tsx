import { useState, type ReactNode } from "react"
import { Button } from "@/components/ui/button"
import { projectName, type GroupsFile } from "@/data/groups"
import type { Item } from "@/data/plan"
import { STATE } from "@/graph/states"
import { copyText } from "@/lib/clipboard"
import { useFormats } from "@/lib/locale"
import { hrefOf, type ProjectRoute } from "@/lib/route"
import { isRule, waitsForOwner } from "@/model/counts"
import { agentBrief, dependenciesOf, evidenceRows, waitsFor, type Dependency, type ItemIndex } from "@/model/details"
import { jumpTo } from "@/model/jump"
import { DEPLOYMENT_WORDS } from "@/model/projects"
import { OTHER_NAME, phaseLabel, phaseTitle, placeOf } from "@/model/tree"
import { AnswerLink, OwnerMark } from "./OwnerMark"
import { ProjectMark } from "./ProjectMark"

const SHOWN = 30
const TEXT = "text-sm whitespace-pre-wrap [overflow-wrap:anywhere]"

function Section({ title, id, children }: { title: string; id?: string; children: ReactNode }) {
  return (
    <section data-testid={id} className="flex flex-col gap-1">
      <h4 className="text-xs font-bold tracking-wide text-muted-foreground uppercase">{title}</h4>
      {children}
    </section>
  )
}

interface LinkContext {
  groups: GroupsFile
  route: ProjectRoute
}

function ItemLinks({ deps, groups, route }: { deps: Dependency[] } & LinkContext) {
  const { number } = useFormats()
  const [all, setAll] = useState(false)
  return (
    <>
      <ul className="flex flex-col gap-1">
        {(all ? deps : deps.slice(0, SHOWN)).map(({ key, item }) => (
          <li key={key}>
            {item ? (
              <a
                href={hrefOf(jumpTo(item, groups, route))}
                className="flex min-h-11 flex-col justify-center rounded-lg border px-2.5 py-1.5 outline-none hover:bg-muted/60 focus-visible:ring-[3px] focus-visible:ring-ring"
              >
                <span className="flex items-center gap-2 text-xs text-muted-foreground">
                  <span className={`size-2 shrink-0 rounded-full ${STATE[item.state].dot}`} />
                  <span className="shrink-0">{STATE[item.state].label}</span>
                  {item.project !== route.project && <ProjectMark project={item.project} />}
                  <span className="min-w-0 truncate font-mono">
                    {item.project === route.project ? item.id : `${projectName(groups, item.project)} · ${item.id}`}
                  </span>
                </span>
                <span className="line-clamp-2 text-sm [overflow-wrap:anywhere]">{item.title}</span>
              </a>
            ) : (
              <span className="block rounded-lg border border-dashed px-2.5 py-1.5 text-sm [overflow-wrap:anywhere]">
                {key} (not in the plan)
              </span>
            )}
          </li>
        ))}
      </ul>
      {!all && deps.length > SHOWN && (
        <Button variant="outline" className="h-10" onClick={() => setAll(true)}>
          Show all {number(deps.length)}
        </Button>
      )}
    </>
  )
}

/** One line that says why an item is not done, when nothing is listed. */
const IDLE: Record<Item["state"], string> = {
  open: "Nothing: it can start.",
  claimed: "Nothing: it is being worked on.",
  in_review: "Its review.",
  done: "Nothing: it is done.",
  cancelled: "Nothing: it was cancelled.",
}

const unfinishedFirst = (deps: Dependency[]) =>
  [...deps].sort((a, b) => Number(a.item?.state === "done") - Number(b.item?.state === "done"))

/** Read the selected item's path and facts from the plan and groups. */
export function ItemDetails({
  itemKey,
  index,
  groups,
  route,
  answered,
}: {
  itemKey: string
  index: ItemIndex
  answered: boolean
} & LinkContext) {
  const { date, number } = useFormats()
  const [copyStatus, setCopyStatus] = useState<string | null>(null)
  const item = index.byKey.get(itemKey)
  if (!item) {
    return (
      <p data-testid="details" className="p-3 text-sm [overflow-wrap:anywhere]">
        There is no item {itemKey} in the plan.
      </p>
    )
  }
  const state = STATE[item.state]
  const wait = waitsFor(item, index)
  const asked = waitsForOwner(item)
  const needs = unfinishedFirst(dependenciesOf(item, index))
  const neededBy = unfinishedFirst((index.dependents.get(item.key) ?? []).filter((i) => !isRule(i)).map((i) => ({ key: i.key, item: i })))
  const rows = evidenceRows(item.evidence)
  const { group, phase } = placeOf(item, groups)
  const named = phaseTitle(groups, item.project, phase, index.byKey.get(`${item.project}:${phase}`)?.title)
  const groupName = groups.groups.find((entry) => entry.id === group)?.name ?? OTHER_NAME
  const choices = item.choices
  const unavailable = "Not available"
  const facts: [string, ReactNode][] = [
    ["Priority", item.priority === null ? null : String(item.priority)],
    ["Owner", item.owner ?? unavailable],
    ["Review tier", item.reviewTier ?? unavailable],
    ["Estimate", item.estimateHours === null ? unavailable : `${item.estimateHours} h`],
    ["Role", item.role],
    ["Claimed by", item.claimedBy],
    ["Created", date(item.createdAt)],
    ["Changed", date(item.updatedAt)],
    ["Done", date(item.doneAt)],
  ]

  return (
    <article data-testid="details" data-key={item.key} className="flex flex-col gap-4 px-3 py-3">
      <header className="flex flex-col gap-1.5">
        <h3 className="text-base font-bold [overflow-wrap:anywhere]">{item.title || item.id}</h3>
        <p data-testid="item-path" className="flex flex-wrap items-center gap-x-1.5 text-sm [overflow-wrap:anywhere]">
          <ProjectMark project={item.project} />
          <span className="min-w-0">{projectName(groups, item.project)}</span>
          <span aria-hidden>›</span>
          <span className="min-w-0">{groupName}</span>
          <span aria-hidden>›</span>
          <span className="min-w-0" title={named.full ?? undefined}>
            {named.title ? <>{named.title} <span className="font-mono text-xs text-muted-foreground">{phaseLabel(phase)}</span></> : phaseLabel(phase)}
          </span>
        </p>
        <p className="font-mono text-xs text-muted-foreground [overflow-wrap:anywhere]">{item.key}</p>
        <p className="flex flex-wrap items-center gap-2 text-sm">
          <span data-testid="state" className={`flex items-center gap-1.5 rounded-full border px-2 py-0.5 font-medium ${state.tint}`}>
            <span className={`size-2 rounded-full ${state.dot}`} />
            {state.label}
          </span>
          {item.state === "done" && <span data-testid="deployment-status" className="text-muted-foreground">{DEPLOYMENT_WORDS[item.deploymentStatus]}</span>}
          {asked && <OwnerMark itemKey={item.key} />}
          {answered && <AnswerLink itemKey={item.key} />}
        </p>
      </header>

      <Section title="Waits for" id="waits">
        {wait.on.length > 0 && <ItemLinks deps={wait.on} groups={groups} route={route} />}
        {wait.owner && <p className="text-sm">{asked ? "The owner: a question or a task only the owner can do." : "The owner. Nothing is asked yet."}</p>}
        {!wait.on.length && !wait.owner && <p className="text-sm">{IDLE[item.state]}</p>}
      </Section>

      {item.cancelReason && (
        <Section title="Cancellation reason">
          <p className={TEXT}>{item.cancelReason}</p>
        </Section>
      )}

      {item.description && (
        <Section title="Description">
          <p className={TEXT}>{item.description}</p>
        </Section>
      )}
      {item.doneCriteria && (
        <Section title="Done when">
          <p className={TEXT}>{item.doneCriteria}</p>
        </Section>
      )}

      <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-1 text-sm">
        {facts.filter(([, value]) => value).map(([name, value]) => (
          <div key={name} className="contents">
            <dt className="text-muted-foreground">{name}</dt>
            <dd className="[overflow-wrap:anywhere]">{value}</dd>
          </div>
        ))}
      </dl>

      {!!choices?.options.length && (
        <Section title="Choices">
          <ul className="flex flex-col gap-2 text-sm">
            {choices.options.map((option) => (
              <li key={option.id} className="[overflow-wrap:anywhere]">
                <p className="font-medium">{option.label}{option.id === choices.default && " · Default"}</p>
                {option.consequence && <p className={TEXT}>{option.consequence}</p>}
              </li>
            ))}
          </ul>
        </Section>
      )}
      {item.answer && (
        <Section title="Recorded answer">
          <p className={TEXT}>{item.answer.text}</p>
          {item.answer.decision && <p className={TEXT}>{item.answer.decision}</p>}
        </Section>
      )}

      <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
        <Button variant="outline" className="h-10" onClick={async () => {
          setCopyStatus(await copyText(agentBrief(item, index)) ? "Brief copied." : "The clipboard is unavailable.")
        }}>
          Copy for an agent
        </Button>
        {copyStatus && <p role="status" className="text-sm text-muted-foreground">{copyStatus}</p>}
      </div>

      {needs.length > 0 && (
        <Section title={`Depends on (${number(needs.length)})`} id="depends-on">
          <ItemLinks deps={needs} groups={groups} route={route} />
        </Section>
      )}
      {neededBy.length > 0 && (
        <Section title={`Needed by (${number(neededBy.length)})`} id="needed-by">
          <ItemLinks deps={neededBy} groups={groups} route={route} />
        </Section>
      )}

      {rows.length > 0 && (
        <Section title="Evidence" id="evidence">
          <ul className="flex flex-col divide-y">
            {rows.map((row, i) => (
              <li key={i} className="flex flex-col py-1 text-sm [overflow-wrap:anywhere]">
                <span className="text-xs text-muted-foreground">
                  {[row.kind, date(row.at), row.verified ? "verified" : null].filter(Boolean).join(" · ")}
                </span>
                {row.parts.length > 0 && (
                  <span className="flex flex-wrap items-center gap-x-3">
                    {row.parts.map((part) =>
                      part.href ? (
                        <a
                          key={part.text}
                          href={part.href}
                          target="_blank"
                          rel="noreferrer"
                          className="inline-flex min-h-10 min-w-10 items-center rounded-md underline underline-offset-4 outline-none focus-visible:ring-[3px] focus-visible:ring-ring"
                        >
                          {part.text}
                        </a>
                      ) : (
                        <span key={part.text}>{part.text}</span>
                      ),
                    )}
                  </span>
                )}
              </li>
            ))}
          </ul>
        </Section>
      )}

      {item.reviews.length > 0 && (
        <Section title="Reviews">
          <ul className="text-sm">
            {item.reviews.map((review, i) => (
              <li key={i} className="[overflow-wrap:anywhere]">
                {review.reviewer}
                {review.family && <span className="text-muted-foreground"> · {review.family}</span>}
              </li>
            ))}
          </ul>
        </Section>
      )}
    </article>
  )
}
