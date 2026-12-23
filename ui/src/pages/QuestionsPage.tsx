import { ChevronDown, ChevronRight } from "lucide-react"
import { useEffect, useState, type RefObject } from "react"
import { Button } from "@/components/ui/button"
import type { GroupsFile } from "@/data/groups"
import { chosenWords, savedKeys } from "@/data/owner"
import type { Owner } from "@/data/useOwner"
import { changeNote, cut, plural, UNREADABLE } from "@/lib/format"
import { hrefOf } from "@/lib/route"
import { isClosed } from "@/model/counts"
import { checked, projectOf, sections, unanswered, type Question } from "@/model/questions"
import { age, Checked, Deadline } from "./questionWords"

interface Props {
  questions: Question[]
  groups: GroupsFile
  owner: Owner
  now: number
  /** The question whose page was open last. */
  cameFrom: RefObject<string | null>
}

export function QuestionsPage({ questions, groups, owner, now, cameFrom }: Props) {
  const { waiting, answered, later, gone } = sections(questions, owner.state ? savedKeys(owner.state) : undefined)
  const [unfolded, setUnfolded] = useState(() => later.some((q) => q.item.key === cameFrom.current))
  useEffect(() => {
    if (cameFrom.current === null) return
    document.querySelector<HTMLElement>(`[data-testid="question"][data-key="${CSS.escape(cameFrom.current)}"] a`)?.focus()
  }, [cameFrom])

  const list = (label: string, found: Question[], line?: (q: Question) => React.ReactNode, more?: React.ReactNode) => (
    <ul aria-label={label} className="flex flex-col gap-2">
      {found.map((question) => {
        const answer = owner.state?.answers.get(question.item.key)
        const settled = isClosed(question.item) || owner.state?.unreadable.has(question.item.key) || answer?.itemChanged === false
        const otherwise = settled ? null : unanswered(question, answer ? null : owner.readAt)
        return <Row key={question.item.key} question={question} groups={groups} now={now} otherwise={otherwise?.short} line={line?.(question)} />
      })}
      {more}
    </ul>
  )

  return (
    <div className="mx-auto flex w-full max-w-3xl flex-col gap-4 px-3 py-4 sm:px-6 sm:py-8">
      <header>
        <h1 className="text-2xl font-semibold tracking-tight">Questions</h1>
        {!waiting.length ? (
          <p className="mt-1 text-sm text-muted-foreground">Nothing waits for your answer.</p>
        ) : owner.state?.canWrite ? (
          <p data-testid="waiting-count" className="mt-1 text-sm text-muted-foreground">
            {plural(waiting.length, "question waits", "questions wait")} for your answer
          </p>
        ) : (
          <p className="mt-1 text-sm text-muted-foreground">It is not known which questions are answered.</p>
        )}
      </header>
      {list("Waiting for your answer", waiting)}
      {answered.length + gone.length > 0 && (
        <section className="flex flex-col gap-2">
          <h2 className="text-sm font-semibold">Answered ({answered.length + gone.length})</h2>
          {list(
            "Answered",
            answered,
            (q) => {
              const answer = owner.state!.answers.get(q.item.key)
              const note = answer ? changeNote(answer.itemChanged) : UNREADABLE
              if (!answer || note) return <span className="text-warn">{note}</span>
              return answer.to && (answer.delivery === "confirmed" ? `Taken by ${answer.to}` : `Not read by ${answer.to} yet`)
            },
            gone.map((key) => {
              const answer = owner.state!.answers.get(key)
              return <GoneRow key={key} itemKey={key} words={answer ? chosenWords(answer) : UNREADABLE} />
            }),
          )}
        </section>
      )}
      {later.length > 0 && (
        <section className="flex flex-col gap-2">
          <Button variant="ghost" className="h-10 gap-2 self-start" aria-expanded={unfolded} onClick={() => setUnfolded(!unfolded)}>
            {unfolded ? <ChevronDown aria-hidden /> : <ChevronRight aria-hidden />}
            Yours later ({later.length})
          </Button>
          {unfolded && (
            <ul aria-label="Yours later" className="flex flex-col gap-2">
              {later.map((question) => (
                <LaterRow key={question.item.key} question={question} groups={groups} />
              ))}
            </ul>
          )}
        </section>
      )}
    </div>
  )
}

const CARD = "flex min-h-12 flex-col gap-1 rounded-xl border bg-card px-3 py-2.5 shadow-xs outline-none hover:bg-muted/60 focus-visible:ring-[3px] focus-visible:ring-ring/50"

/** An answer for a key that the plan does not hold. */
function GoneRow({ itemKey, words }: { itemKey: string; words: string }) {
  return (
    <li data-testid="question" data-key={itemKey}>
      <a href={hrefOf({ page: "questions", key: itemKey })} className={CARD}>
        <span className="font-mono text-sm [overflow-wrap:anywhere]">{itemKey}</span>
        <span className="text-sm [overflow-wrap:anywhere]">{words}</span>
      </a>
    </li>
  )
}

/** An item that is not asked yet: what it is, and why not. */
function LaterRow({ question, groups }: { question: Question; groups: GroupsFile }) {
  const { item, later } = question
  return (
    <li data-testid="question" data-key={item.key}>
      <a href={hrefOf({ page: "questions", key: item.key })} className={CARD}>
        <span className="font-medium [overflow-wrap:anywhere]">{item.title || item.id}</span>
        <span className="flex flex-wrap gap-x-3 text-xs text-muted-foreground">
          <span>{projectOf(question, groups)}</span>
          <span className="font-mono text-[11px] [overflow-wrap:anywhere]">{item.key}</span>
        </span>
        <span data-testid="reason" className="text-sm [overflow-wrap:anywhere]">
          {later}
        </span>
      </a>
    </li>
  )
}

interface RowProps {
  question: Question
  groups: GroupsFile
  now: number
  otherwise?: string
  line?: React.ReactNode
}

function Row({ question, groups, now, otherwise, line }: RowProps) {
  const { item, parts, blocked } = question
  const check = checked(parts.live, now)
  return (
    <li data-testid="question" data-key={item.key}>
      <a
        href={hrefOf({ page: "questions", key: item.key })}
        className={CARD}
      >
        <span className="font-medium [overflow-wrap:anywhere]">{item.title || item.id}</span>
        <span className="flex flex-wrap gap-x-3 text-xs text-muted-foreground">
          <span>{projectOf(question, groups)}</span>
          {item.wait === "task" && <span>a task for you</span>}
          {blocked.length > 0 && <span>Blocks {plural(blocked.length, "item")}</span>}
          <span>{age(item.createdAt, now)}</span>
          <Deadline day={item.choices?.deadline ?? null} now={now} />
          <span className="font-mono text-[11px] [overflow-wrap:anywhere]">{item.key}</span>
        </span>
        {!blocked.length && !isClosed(item) && item.choices?.blocks && (
          <span data-testid="holds" className="text-sm [overflow-wrap:anywhere]">
            It holds up: {cut(item.choices.blocks)}
          </span>
        )}
        {otherwise && (
          <span data-testid="otherwise" className="text-sm [overflow-wrap:anywhere]">
            {otherwise}
          </span>
        )}
        {check && <Checked check={check} />}
        {line && <span className="text-xs text-muted-foreground [overflow-wrap:anywhere]">{line}</span>}
      </a>
    </li>
  )
}
