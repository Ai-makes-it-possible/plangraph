import { ArrowLeft } from "lucide-react"
import { useEffect, useRef } from "react"
import type { GroupsFile } from "@/data/groups"
import type { PlanFile } from "@/data/plan"
import type { Answers } from "@/data/useAnswers"
import type { Owner } from "@/data/useOwner"
import { day, plural } from "@/lib/format"
import { hrefOf } from "@/lib/route"
import type { ItemIndex } from "@/model/details"
import { decisionParts } from "@/model/decisionParts"
import { jumpTo } from "@/model/jump"
import { projectOf, type Question } from "@/model/questions"
import { AnswerForm } from "./AnswerForm"
import { age, Deadline } from "./questionWords"
import { References } from "./References"

const IMPORTANT = 3
const LINK = "rounded-md outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50"

interface Props {
  question: Question
  index: ItemIndex
  plan: PlanFile
  groups: GroupsFile
  owner: Owner
  answers: Answers
  now: number
}

export function QuestionView({ question, index, plan, groups, owner, answers, now }: Props) {
  const { item, parts, blocked, missing } = question
  const here = { page: "questions", key: item.key } as const
  const heading = useRef<HTMLHeadingElement>(null)
  useEffect(() => heading.current?.focus(), [])
  // A changed question is to be read again from its top, not from where "Save answer" is.
  const changed = answers.draft(item.key)?.changed
  useEffect(() => {
    if (changed) heading.current?.parentElement?.scrollIntoView()
  }, [changed])
  // Text of its own that the description had before the change and no longer has.
  const removed = !parts.body && decisionParts(changed?.before ?? "").body !== ""
  return (
    <article data-testid="question-view" className="mx-auto flex w-full max-w-2xl flex-col gap-5 px-3 py-4 sm:px-6 sm:py-8">
      <a href={hrefOf({ page: "questions", key: null })} className={`${LINK} flex min-h-10 items-center gap-1.5 self-start text-sm text-muted-foreground hover:underline`}>
        <ArrowLeft className="size-4" aria-hidden /> All questions
      </a>
      <header className="flex flex-col gap-1.5">
        <p className="flex flex-wrap gap-x-3 text-xs text-muted-foreground">
          <span>{projectOf(question, groups)}</span>
          <span>{age(item.createdAt, now)}</span>
          <Deadline day={item.choices?.deadline ?? null} now={now} />
          <span className="font-mono text-[11px] [overflow-wrap:anywhere]">{item.key}</span>
        </p>
        <h1 ref={heading} tabIndex={-1} className={`${LINK} text-xl font-semibold tracking-tight [overflow-wrap:anywhere] sm:text-2xl`}>{item.title || item.id}</h1>
        {parts.live?.read && (
          <p className="text-xs text-muted-foreground [overflow-wrap:anywhere]">
            Checked {day(parts.live.at)} UTC, {parts.live.source}
          </p>
        )}
      </header>

      {missing.length > 0 && item.state !== "done" && item.state !== "cancelled" && (
        <p data-testid="not-ready" className="rounded-lg border border-dashed p-3 text-sm">
          Not ready to answer: {missing.join(", ")}.
        </p>
      )}

      <section data-testid="blocks" className="flex flex-col gap-1.5">
        <h2 className="text-sm font-semibold">Blocks {plural(blocked.length, "item")}</h2>
        {blocked.length > 0 && (
          <ul className="flex flex-col gap-1">
            {blocked.slice(0, IMPORTANT).map((each) => (
              <li key={each.key}>
                <a href={hrefOf(jumpTo(each, groups, here))} className={`${LINK} flex min-h-10 items-center gap-2 border px-2.5 py-1 text-sm hover:bg-muted/60`}>
                  <span className="min-w-0 [overflow-wrap:anywhere]">{each.title || each.id}</span>
                  <span className="ml-auto max-w-[40%] shrink-0 truncate font-mono text-[11px] text-muted-foreground">{each.key}</span>
                </a>
              </li>
            ))}
          </ul>
        )}
        {item.choices?.blocks && <p className="text-sm [overflow-wrap:anywhere]">It holds up: {item.choices.blocks}</p>}
      </section>

      <AnswerForm question={question} owner={owner} answers={answers} />

      <References question={question} index={index} plan={plan} groups={groups} />

      {(parts.body || removed) && (
        <details open={typeof changed?.before === "string"}>
          <summary className={`${LINK} min-h-10 cursor-pointer py-2.5 text-sm font-semibold`}>Full description</summary>
          <p className="mt-2 text-sm whitespace-pre-wrap [overflow-wrap:anywhere]">{parts.body || "The description was removed."}</p>
        </details>
      )}
    </article>
  )
}
