import { ArrowLeft } from "lucide-react"
import { useEffect, useRef } from "react"
import type { GroupsFile } from "@/data/groups"
import type { PlanFile } from "@/data/plan"
import { changeOf, type Answers } from "@/data/useAnswers"
import type { Owner } from "@/data/useOwner"
import { useRecorded } from "@/data/useRecorded"
import { useFormats } from "@/lib/locale"
import { hrefOf } from "@/lib/route"
import type { ItemIndex } from "@/model/details"
import { isClosed, waitsForOwner } from "@/model/counts"
import { jumpTo } from "@/model/jump"
import { answerable, checked, projectOf, type Question } from "@/model/questions"
import { historyOf } from "@/model/history"
import { textParts, type TextPart } from "@/model/steps"
import { AnswerForm } from "./AnswerForm"
import { ProjectMark } from "./ProjectMark"
import { age, Checked, Deadline } from "./questionWords"
import { PastAnswer } from "./PastAnswer"
import { References } from "./References"
import { GuideSummary, GuideText, NO_GUIDE } from "./TaskGuide"
import { LiftList } from "./LiftList"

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
  const { date, plural } = useFormats()
  const { item, parts, blocked, unsaid, guide } = question
  const here = { page: "questions", key: item.key } as const
  const heading = useRef<HTMLHeadingElement>(null)
  useEffect(() => heading.current?.focus(), [])
  const changed = changeOf(answers.draft(item.key), item.description)
  // A refused save is to be read again from the top of the question, not from where "Save answer" is.
  const refused = answers.draft(item.key)?.changed
  useEffect(() => {
    if (refused) heading.current?.parentElement?.scrollIntoView()
  }, [refused])
  // Text of its own that the description had before the change and no longer has.
  const removed = !parts.body && !!changed?.hadText
  const check = checked(parts.live, now)
  const holds = isClosed(item) ? null : item.choices?.blocks
  const text = guide ? <GuideText guide={guide} /> : <Text parts={textParts(parts.body)} />
  const answer = owner.state?.answers.get(item.key)
  const lift = owner.state?.lists?.get(item.key)
  // It is read before a choice; folded once it needs no answer, and where a change of it is to be shown.
  // What is over is read as it was asked: its text, its options and what was answered.
  const over = isClosed(item)
  const { items: recorded } = useRecorded(owner, over || !item.waitsOnOperator)
  const past = over || !item.waitsOnOperator ? historyOf([item], owner.state?.answers, owner.state?.unreadable ?? new Map(), recorded).find((each) => each.key === item.key) : undefined
  const upfront = !!parts.body && (over || waitsForOwner(item)) && answer?.itemChanged !== false && !changed?.differed
  // Nothing is saved against a text that was not open since it changed: until a save, it cannot be folded.
  const unread = !!changed?.differed || (answerable(item) && !!answer && answer.itemChanged !== false)
  return (
    <article data-testid="question-view" className="mx-auto flex w-full max-w-2xl flex-col gap-5 px-3 py-4 sm:px-6 sm:py-8">
      <a href={hrefOf({ page: "questions", key: null })} className={`${LINK} flex min-h-10 items-center gap-1.5 self-start text-sm text-muted-foreground hover:underline`}>
        <ArrowLeft className="size-4" aria-hidden /> All questions
      </a>
      <header className="flex flex-col gap-1.5">
        <p className="flex flex-wrap gap-x-3 text-xs text-muted-foreground">
          <span className="flex items-center gap-1.5">
            <ProjectMark project={item.project} />
            {projectOf(question, groups)}
          </span>
          <span>{age(item.createdAt, now, plural)}</span>
          <Deadline day={item.choices?.deadline ?? null} now={now} />
          <span className="font-mono text-[11px] [overflow-wrap:anywhere]">{item.key}</span>
        </p>
        <h1 ref={heading} tabIndex={-1} className={`${LINK} text-xl font-semibold tracking-tight [overflow-wrap:anywhere] sm:text-2xl`}>{item.title || item.id}</h1>
        {check && <Checked check={check} />}
      </header>

      {unsaid.length > 0 && (
        <p data-testid="unsaid" className="text-xs text-muted-foreground">
          This question does not {either(unsaid)}.
        </p>
      )}

      {(blocked.length > 0 || holds) && (
        <section data-testid="blocks" className="flex flex-col gap-1.5">
          {blocked.length > 0 && (
            <>
              <h2 className="text-sm font-semibold">Blocks {plural(blocked.length, "item")}</h2>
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
            </>
          )}
          {holds && <p className="text-sm [overflow-wrap:anywhere]">It holds up: {holds}</p>}
        </section>
      )}

      {guide && <GuideSummary guide={guide} />}
      {guide && !guide.steps && !isClosed(item) && (
        <p data-testid="no-guide" className="text-sm font-medium">
          {NO_GUIDE}
        </p>
      )}

      {upfront && (
        <section data-testid="question-text" className="flex flex-col gap-2">
          {text}
        </section>
      )}

      {past && (
        <section className="flex flex-col gap-2">
          {!!item.choices?.options.length && (
            <ul aria-label="Options as they were" data-testid="past-options" className="flex flex-col gap-1">
              {item.choices.options.map((option) => (
                <li key={option.id} className="rounded-lg border px-3 py-2 text-sm [overflow-wrap:anywhere]">
                  <span className="font-medium">{option.label}</span>
                  {option.consequence && <span className="block text-muted-foreground">{option.consequence}</span>}
                </li>
              ))}
            </ul>
          )}
          <PastAnswer past={past} planOnly />
          {past.when && (
            <p data-testid="past-when" className="text-xs text-muted-foreground">
              {past.when.label} {date(past.when.at) ?? past.when.at}
            </p>
          )}
        </section>
      )}

      {lift && <LiftList list={lift} options={item.choices?.options ?? []} />}

      <AnswerForm question={question} owner={owner} answers={answers} />

      <References question={question} index={index} plan={plan} groups={groups} />

      {((parts.body && !upfront) || removed) && (
        <details open={unread}>
          <summary
            onClick={unread ? (event) => event.preventDefault() : undefined}
            className={`disclosure ${LINK} min-h-10 ${unread ? "cursor-default" : "cursor-pointer"} py-2.5 text-sm font-semibold`}
          >
            Full description
          </summary>
          <div className="mt-2 flex flex-col gap-2">
            {parts.body ? text : <p className="text-sm">The description was removed.</p>}
          </div>
        </details>
      )}
    </article>
  )
}

/** "a, b or c" */
const either = (words: string[]) => (words.length > 1 ? `${words.slice(0, -1).join(", ")} or ${words.at(-1)}` : words[0])

function Text({ parts }: { parts: TextPart[] }) {
  return parts.map((part, i) =>
    "steps" in part ? (
      <ol key={i} start={part.start} className="flex list-decimal flex-col gap-1 pl-8 text-sm [overflow-wrap:anywhere]">
        {part.steps.map((step, n) => (
          <li key={n}>{step}</li>
        ))}
      </ol>
    ) : (
      <p key={i} className="text-sm whitespace-pre-wrap [overflow-wrap:anywhere]">
        {part.text}
      </p>
    ),
  )
}
