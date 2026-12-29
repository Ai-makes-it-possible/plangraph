import { PageTitle } from "@/shell/PageTitle"
import { ChevronDown, ChevronRight } from "lucide-react"
import { useEffect, useState, type Dispatch, type RefObject, type SetStateAction } from "react"
import { Button } from "@/components/ui/button"
import { projectName, type GroupsFile } from "@/data/groups"
import { chosenWords, reminding, savedKeys } from "@/data/owner"
import type { Owner } from "@/data/useOwner"
import { changeNote, cut, UNREADABLE, wayLine } from "@/lib/format"
import { useFormats } from "@/lib/locale"
import { hrefOf } from "@/lib/route"
import { isClosed, isTask } from "@/model/counts"
import { checked, projectOf, reminders, sections, unanswered, type Question } from "@/model/questions"
import { Parts } from "./Parts"
import { ProjectFilter } from "./ProjectFilter"
import { ProjectMark, useColour } from "./ProjectMark"
import { age, Checked, Deadline } from "./questionWords"
import { NO_GUIDE } from "./TaskGuide"

export interface QuestionsView {
  /** The one project that is shown; null for all. */
  project: string | null
  show: "all" | "questions" | "tasks"
}

const SHOWS = [
  ["all", "All"],
  ["questions", "Questions"],
  ["tasks", "Tasks"],
] as const
const shows = (show: QuestionsView["show"], question: Question) => show === "all" || isTask(question.item) === (show === "tasks")

/** "2 questions wait for your answer", with the tasks named where there are some. */
function waitingWords(waiting: Question[], plural: ReturnType<typeof useFormats>["plural"]) {
  const tasks = waiting.filter((q) => isTask(q.item)).length
  const questions = waiting.length - tasks
  if (!tasks) return `${plural(questions, "question waits", "questions wait")} for your answer`
  if (!questions) return `${plural(tasks, "task waits", "tasks wait")} for you`
  return `${plural(questions, "question")} and ${plural(tasks, "task")} wait for you`
}

const projectIn = (key: string) => key.slice(0, key.indexOf(":"))

interface Props {
  view: [QuestionsView, Dispatch<SetStateAction<QuestionsView>>]
  questions: Question[]
  groups: GroupsFile
  owner: Owner
  now: number
  /** The question whose page was open last. */
  cameFrom: RefObject<string | null>
}

export function QuestionsPage({ questions, groups, owner, now, cameFrom, view: [view, setView] }: Props) {
  const { number, plural, time } = useFormats()
  const days = reminders(owner.state ? reminding(owner.state) : undefined, now)
  const all = sections(questions, owner.state ? savedKeys(owner.state) : undefined, days)
  const listed = [...[...all.waiting, ...all.unguided, ...all.answered, ...all.later, ...all.reminded].map((q) => q.item.project), ...all.gone.map(projectIn)]
  const counts = new Map(listed.map((name) => [name, all.waiting.filter((q) => q.item.project === name && shows(view.show, q)).length]))
  const project = view.project !== null && counts.has(view.project) ? view.project : null
  const of = (name: string) => project === null || project === name
  const narrowed = (found: Question[]) => found.filter((q) => of(q.item.project) && shows(view.show, q))
  const inProject = all.waiting.filter((q) => of(q.item.project))
  const [waiting, unguided, answered, later] = [narrowed(all.waiting), narrowed(all.unguided), narrowed(all.answered), narrowed(all.later)]
  const reminded = narrowed(all.reminded)
  /** That more information was asked for, while the question is open. */
  const askedFor = ({ item }: Question) => {
    const asked = owner.state?.asked?.get(item.key)
    if (asked?.unreadable) return "You asked for more information; this page cannot read it."
    const request = asked?.request
    if (!request) return undefined
    return request.itemChanged === false ? `You asked for more information on ${time(request.at)}` : "The text was changed since"
  }
  const bare = all.unguided.length
  // What the plan no longer holds cannot be told to be a question or a task.
  const gone = view.show === "all" ? all.gone.filter((key) => of(projectIn(key))) : []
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
        return <Row key={question.item.key} question={question} groups={groups} now={now} otherwise={otherwise?.short} line={line ? line(question) : askedFor(question)} />
      })}
      {more}
    </ul>
  )

  return (
    <div className="mx-auto flex w-full max-w-3xl flex-col gap-4 px-3 py-4 sm:px-6 sm:py-8">
      <header>
        <PageTitle>Questions</PageTitle>
        <div className="mt-2 flex">
          <Parts history={false} />
        </div>
        {!all.waiting.length ? (
          <p className="mt-1 text-sm text-muted-foreground">Nothing waits for your answer.{bare > 0 && ` ${plural(bare, "task has", "tasks have")} no guide yet.`}</p>
        ) : owner.state?.canWrite ? (
          <p className="mt-1 text-sm text-muted-foreground">
            <span data-testid="waiting-count">{waitingWords(all.waiting, plural)}</span>
            {bare > 0 && (
              <>
                {" · "}
                <span data-testid="unguided-count">{plural(bare, "more task has", "more tasks have")} no guide yet</span>
              </>
            )}
          </p>
        ) : (
          <p className="mt-1 text-sm text-muted-foreground">It is not known which questions are answered.</p>
        )}
      </header>
      <div role="group" aria-label="Show" className="flex flex-wrap gap-2">
        {SHOWS.map(([show, label]) => (
          <Button key={show} variant={view.show === show ? "default" : "outline"} className="h-10" aria-pressed={view.show === show} onClick={() => setView({ ...view, show })}>
            {label} <span className="tabular-nums">{number(inProject.filter((q) => shows(show, q)).length)}</span>
          </Button>
        ))}
      </div>
      <ProjectFilter counts={counts} groups={groups} chosen={project} choose={(chosen) => setView({ ...view, project: chosen })} />
      {list("Waiting for your answer", waiting)}
      {answered.length + gone.length > 0 && (
        <section className="flex flex-col gap-2">
          <h2 className="text-sm font-semibold">Answered ({number(answered.length + gone.length)})</h2>
          {list(
            "Answered",
            answered,
            (q) => {
              const answer = owner.state!.answers.get(q.item.key)
              const note = answer ? changeNote(answer.itemChanged) : UNREADABLE
              if (!answer || note) return <span className="text-warn">{note}</span>
              return wayLine(answer, time)
            },
            gone.map((key) => {
              const answer = owner.state!.answers.get(key)
              return <GoneRow key={key} itemKey={key} groups={groups} words={answer ? chosenWords(answer) : UNREADABLE} />
            }),
          )}
        </section>
      )}
      <Folded name="Later" found={reminded} cameFrom={cameFrom}>
        {list("Later", reminded, (q) => `Remind me on ${days.get(q.item.key)}`)}
      </Folded>
      <Folded name="Tasks without a guide yet" found={unguided} cameFrom={cameFrom}>
        {list("Tasks without a guide yet", unguided)}
      </Folded>
      <Folded name="Yours later" found={later} cameFrom={cameFrom}>
        <ul aria-label="Yours later" className="flex flex-col gap-2">
          {later.map((question) => (
            <LaterRow key={question.item.key} question={question} groups={groups} />
          ))}
        </ul>
      </Folded>
    </div>
  )
}

interface FoldedProps {
  name: string
  found: Question[]
  cameFrom: RefObject<string | null>
  children: React.ReactNode
}

/** A closed line with its number; it stands open on the way back from one of its rows. */
function Folded({ name, found, cameFrom, children }: FoldedProps) {
  const { number } = useFormats()
  const [open, setOpen] = useState(() => found.some((q) => q.item.key === cameFrom.current))
  if (!found.length) return null
  return (
    <section className="flex flex-col gap-2">
      <Button variant="ghost" className="h-10 gap-2 self-start" aria-expanded={open} onClick={() => setOpen(!open)}>
        {open ? <ChevronDown aria-hidden /> : <ChevronRight aria-hidden />}
        {name} ({number(found.length)})
      </Button>
      {open && children}
    </section>
  )
}

const CARD = "flex min-h-12 flex-col gap-1 rounded-xl border bg-card px-3 py-2.5 shadow-xs outline-none hover:bg-muted/60 focus-visible:ring-[3px] focus-visible:ring-ring/50"

function ProjectName({ project, name }: { project: string; name: string }) {
  return (
    <span className="flex items-center gap-1.5">
      <ProjectMark project={project} />
      {name}
    </span>
  )
}

/** An answer for a key that the plan does not hold. */
function GoneRow({ itemKey, words, groups }: { itemKey: string; words: string; groups: GroupsFile }) {
  return (
    <li data-testid="question" data-key={itemKey}>
      <a href={hrefOf({ page: "questions", key: itemKey })} data-project-colour={useColour(projectIn(itemKey))} className={`${CARD} project-edge`}>
        <ProjectName project={projectIn(itemKey)} name={projectName(groups, projectIn(itemKey))} />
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
      <a href={hrefOf({ page: "questions", key: item.key })} data-project-colour={useColour(item.project)} className={`${CARD} project-edge`}>
        <span className="font-medium [overflow-wrap:anywhere]">{item.title || item.id}</span>
        <span className="flex flex-wrap gap-x-3 text-xs text-muted-foreground">
          <ProjectName project={item.project} name={projectOf(question, groups)} />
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
  const { plural } = useFormats()
  const { item, parts, blocked } = question
  const check = checked(parts.live, now)
  return (
    <li data-testid="question" data-key={item.key}>
      <a
        href={hrefOf({ page: "questions", key: item.key })}
        data-project-colour={useColour(item.project)}
        className={`${CARD} project-edge`}
      >
        <span className="font-medium [overflow-wrap:anywhere]">{item.title || item.id}</span>
        <span className="flex flex-wrap gap-x-3 text-xs text-muted-foreground">
          <ProjectName project={item.project} name={projectOf(question, groups)} />
          {isTask(item) && <span>a task for you</span>}
          {blocked.length > 0 && <span>Blocks {plural(blocked.length, "item")}</span>}
          <span>{age(item.createdAt, now, plural)}</span>
          <Deadline day={item.choices?.deadline ?? null} now={now} />
          <span className="font-mono text-[11px] [overflow-wrap:anywhere]">{item.key}</span>
        </span>
        {!blocked.length && !isClosed(item) && item.choices?.blocks && (
          <span data-testid="holds" className="text-sm [overflow-wrap:anywhere]">
            It holds up: {cut(item.choices.blocks)}
          </span>
        )}
        {question.guide && !question.guide.steps && !isClosed(item) && (
          <span data-testid="no-guide" className="text-sm">
            {NO_GUIDE}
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
