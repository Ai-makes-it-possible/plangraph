import { Check } from "lucide-react"
import { useEffect, useState } from "react"
import { Button } from "@/components/ui/button"
import { chosenWords, type Answer } from "@/data/owner"
import { changeOf, type Answers, type AnswerStatus } from "@/data/useAnswers"
import type { Owner } from "@/data/useOwner"
import { changeNote, savedUnder, timedWayLine, UNREADABLE } from "@/lib/format"
import { useFormats } from "@/lib/locale"
import { copyText } from "@/lib/clipboard"
import { hasOptions, isClosed, waitsForOwner } from "@/model/counts"
import { answerable, marks, unanswered, type Question } from "@/model/questions"
import { NotYet } from "./NotYet"

/** The most that the service takes. */
const TEXT_MAX = 2000
const EMPTY: Pick<Answer, "options" | "labels" | "text"> = { options: [], labels: [], text: "" }
const FIELD = "w-full rounded-lg border bg-card p-3 text-sm outline-none focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50 disabled:opacity-60"

export function AnswerForm({ question, owner, answers }: { question: Question; owner: Owner; answers: Answers }) {
  const { time } = useFormats()
  const { item } = question
  const { key } = item
  const answer = owner.state?.answers.get(key)
  const unreadable = !!owner.state?.unreadable.has(key)
  const draft = answers.draft(key)
  const changed = changeOf(draft, item.description)
  const busy = answers.busy(key)
  // A request kept from before the reload has no outcome yet.
  const status: AnswerStatus | undefined = answers.status(key) ?? (draft?.request ? { kind: "unconfirmed" } : undefined)
  const newer = status?.kind === "conflict" ? answer : undefined
  const open = answerable(item)
  // Why it is not asked, until the owner has said something.
  const reason = answer || unreadable ? null : question.later
  // An answer to the question as it is now leaves nothing to happen without one.
  const otherwise = question.later || unreadable || answer?.itemChanged === false ? null : unanswered(question, answer ? null : owner.readAt)
  // Only what is asked offers options; words are taken for all that is the owner's.
  const offered = waitsForOwner(item) && hasOptions(item) ? item.choices!.options : []
  const lift = owner.state?.lists?.get(key)
  const { multiple } = question
  const saved = answer?.itemChanged === false ? answer : EMPTY
  // A choice counts only while the option reads as it did when it was chosen; the one that lifts,
  // only over the list it was chosen over.
  const reads = (o: (typeof offered)[number]) =>
    (o.id !== lift?.option || draft?.lift === lift.sha256) && draft?.options.some((d) => d.id === o.id && d.label === o.label && d.consequence === o.consequence)
  // A saved choice is marked only where the option reads as the words stored with it. The one that
  // lifts is never carried over: it is chosen anew, over the list on the page.
  const picked = (o: (typeof offered)[number]) =>
    o.id !== lift?.option && saved.options.includes(o.id) && [o.label, undefined].includes(saved.labels[saved.options.indexOf(o.id)])
  const chosen = offered.filter((o) => (draft ? reads(o) : picked(o)))
  const filled = { options: chosen.map((o) => o.id), text: draft?.text ?? saved.text }
  const page = { options: filled.options, shown: item.shown, description: item.description, lift: lift?.sha256 }
  const change = (ids: string[], text: string) => answers.change(key, offered.filter((o) => ids.includes(o.id)), text, item.description, lift?.sha256)
  const blank = !filled.options.length && !filled.text.trim()
  // Typing needs a viewer who is known and may write.
  const locked = !owner.mayType || busy || !!newer
  const closed = !owner.known
    ? "Waiting for the service to say who is logged in."
    : owner.failure === null || owner.failure === "refused"
      ? "Only the owner can save answers"
      : "Saving is not reachable now"

  const choose = (id: string) => {
    const has = filled.options.includes(id)
    const next = !multiple ? [id] : offered.map((o) => o.id).filter((each) => (each === id ? !has : filled.options.includes(each)))
    change(next, filled.text)
  }

  useEffect(() => {
    if (!open || locked) return
    const onKey = (event: KeyboardEvent) => {
      const option = /^[1-9]$/.test(event.key) ? offered[Number(event.key) - 1] : undefined
      if (!option || event.ctrlKey || event.metaKey || event.altKey) return
      const target = event.target as HTMLElement
      if (target.closest?.('textarea, [contenteditable], input:not([type="radio"]):not([type="checkbox"])')) return
      event.preventDefault()
      choose(option.id)
    }
    addEventListener("keydown", onKey)
    return () => removeEventListener("keydown", onKey)
  })

  const words = () => {
    if (newer) {
      const note = changeNote(newer.itemChanged)
      return `A newer answer is saved. ${savedUnder(newer.login, newer.at, owner.state?.login ?? null, time)}: ${chosenWords(newer)}.${note ? ` ${note}` : ""} Replace it with yours?`
    }
    if (status?.kind === "saving") return "Saving…"
    if (status?.kind === "unconfirmed") return "Not confirmed yet"
    if (status?.kind === "refused") return `Not saved: ${status.reason}`
    // An answer saved before the change is not one to the question shown now.
    if (unreadable || changed) return null
    if (answer) return savedUnder(answer.login, answer.at, owner.state!.login, time)
    // The service tells only who may write which questions are answered.
    return open && !question.later && owner.state?.canWrite ? "Not answered yet" : null
  }

  return (
    <section className="flex flex-col gap-3">
      <div className="flex flex-col gap-1">
        <p role="status" data-testid="answer-status" className="text-sm font-medium [overflow-wrap:anywhere] empty:hidden">
          {changed && <span className="block">The question has changed. Please read it again.</span>}
          {unreadable && <span className="block">{UNREADABLE}</span>}
          {words()}
        </p>
        {answer && !newer && (
          <>
            <p data-testid="your-answer" className="text-sm [overflow-wrap:anywhere]">
              Your answer: {chosenWords(answer)}
            </p>
            {timedWayLine(answer, time) && (
              <p data-testid="delivery" className="text-xs text-muted-foreground [overflow-wrap:anywhere]">
                {timedWayLine(answer, time)}
              </p>
            )}
            {answer.itemChanged !== false && (
              <p data-testid="changed" className="text-sm text-warn">
                {changeNote(answer.itemChanged)}
                {open && " You can answer it again below."}
              </p>
            )}
          </>
        )}
        {unreadable && open && !locked && <p className="text-sm">A new answer replaces it.</p>}
      </div>

      {!open ? (
        <>
          <p className="text-sm text-muted-foreground">
            {isClosed(item)
              ? "This question is closed."
              : waitsForOwner(item)
                ? "This cannot be answered now."
                : question.later
                  ? `${question.later}.`
                  : "This item does not wait for you."}
          </p>
          {owner.canWrite && <NotYet question={question} owner={owner} learn={answers.learn} closed />}
        </>
      ) : (
        <>
          {reason && (
            <p data-testid="later-reason" className="text-sm [overflow-wrap:anywhere]">
              {reason}.
            </p>
          )}
          {otherwise && (
            <p data-testid="otherwise" className="text-sm [overflow-wrap:anywhere]">
              {otherwise.sentence}
            </p>
          )}
          {offered.length > 0 && (
            <fieldset disabled={locked} className="flex min-w-0 flex-col gap-2">
              <legend className="sr-only">Your answer</legend>
              {offered.map((option) => (
                <label
                  key={option.id}
                  className="relative flex min-h-12 items-start gap-3 rounded-lg border bg-card p-3 has-checked:border-ring has-checked:bg-muted has-disabled:opacity-60 has-focus-visible:ring-[3px] has-focus-visible:ring-ring/50"
                >
                  <input
                    type={multiple ? "checkbox" : "radio"}
                    name={`answer-${key}`}
                    checked={filled.options.includes(option.id)}
                    onChange={() => choose(option.id)}
                    className="peer absolute inset-0 size-full cursor-pointer opacity-0"
                  />
                  <span
                    aria-hidden
                    className={`mt-0.5 flex size-5 shrink-0 items-center justify-center border-2 text-transparent peer-checked:border-primary peer-checked:bg-primary peer-checked:text-primary-foreground ${multiple ? "rounded" : "rounded-full"}`}
                  >
                    <Check className="size-3.5" />
                  </span>
                  <span className="min-w-0 [overflow-wrap:anywhere]">
                    <span className="text-sm font-medium">{option.label}</span>
                    {marks(question, option.id).map((mark) => (
                      <span key={mark} data-testid="mark" className="ml-2 inline-block rounded-full border px-1.5 text-xs whitespace-nowrap text-muted-foreground">
                        {mark}
                      </span>
                    ))}
                    {option.consequence && <span className="block text-sm text-muted-foreground">{option.consequence}</span>}
                  </span>
                </label>
              ))}
              {!multiple && filled.options.length > 0 && (
                <Button variant="ghost" className="h-10 self-start" onClick={() => change([], filled.text)}>
                  Clear choice
                </Button>
              )}
            </fieldset>
          )}
          <label className="flex flex-col gap-1 text-sm font-medium">
            In your own words
            <textarea
              rows={3}
              maxLength={TEXT_MAX}
              disabled={locked}
              value={filled.text}
              onChange={(event) => change(filled.options, event.target.value)}
              className={`${FIELD} font-normal`}
            />
          </label>
          {!owner.mayType ? (
            <p data-testid="answer-reason" className="text-sm text-muted-foreground">
              {closed}
            </p>
          ) : owner.canWrite ? (
            <div className="flex flex-wrap gap-2">
              {newer ? (
                <>
                  <Button className="h-10" onClick={() => answers.replace(key, newer, page)}>
                    Replace it
                  </Button>
                  <Button variant="outline" className="h-10" onClick={() => answers.keep(key)}>
                    Keep that answer
                  </Button>
                </>
              ) : (
                <Button className="h-10 min-w-32" disabled={busy || !draft || (blank && !draft.request)} onClick={() => answers.save(key, page)}>
                  {draft?.request && !busy ? "Try again" : "Save answer"}
                </Button>
              )}
            </div>
          ) : (
            <CopyAnswer blank={blank} text={`${key}\nOptions: ${filled.options.join(", ") || "none"}\n${filled.text}`} />
          )}
          {owner.canWrite && <NotYet question={question} owner={owner} learn={answers.learn} />}
        </>
      )}
    </section>
  )
}

/** Where the service cannot be reached for now, the answer can be taken along. */
function CopyAnswer({ blank, text }: { blank: boolean; text: string }) {
  const [copied, setCopied] = useState<{ text: string; done: boolean } | null>(null)
  const current = copied?.text === text ? copied : null
  const copy = async () => setCopied({ text, done: await copyText(text) })
  return (
    <div className="flex flex-col gap-2">
      <p data-testid="answer-reason" className="text-sm text-muted-foreground">
        Saving is not reachable now
      </p>
      <Button variant="outline" className="h-10 self-start" disabled={blank} onClick={copy}>
        Copy answer
      </Button>
      {current?.done && <p className="text-sm">Copied</p>}
      {current && !current.done && (
        <label className="flex flex-col gap-1 text-sm font-medium">
          Copy this text
          <textarea readOnly rows={4} value={text} onFocus={(event) => event.target.select()} className={`${FIELD} font-normal`} />
        </label>
      )}
    </div>
  )
}
