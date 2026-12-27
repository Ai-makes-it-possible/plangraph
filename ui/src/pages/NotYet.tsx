/** The two ways out of a question that are no answer: later, or tell me more. Of a closed one only what is pending can be taken back. */
import { useState } from "react"
import { Button } from "@/components/ui/button"
import { reminding } from "@/data/owner"
import { digest, type LaterRequest, type MoreRequest } from "@/data/send"
import type { Answers } from "@/data/useAnswers"
import type { Owner } from "@/data/useOwner"
import { slotOf } from "@/data/viewer"
import { useFormats } from "@/lib/locale"
import { useNow } from "@/lib/useNow"
import { dropStored, readStored, writeStored } from "@/lib/useStored"
import { requestLine } from "@/model/answerWay"
import { localDay, type Question } from "@/model/questions"

/** The most that the service takes. */
const TEXT_MAX = 2000
const FIELD = "w-full rounded-lg border bg-card p-3 text-sm font-normal outline-none focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50 disabled:opacity-60"

/** A request as it was sent; repeated unchanged while its outcome is not known. */
type Kept = { kind: "later"; request: LaterRequest } | { kind: "more"; request: MoreRequest }

/** What a deadline that passes before `day` will have done by then. */
function passed({ item, parts }: Question, day: string): string | null {
  const { choices } = item
  const by = choices?.deadline
  if (!by || !day || by >= day) return null
  const taken = choices.options.find((option) => option.id === choices.default)?.label
  const then = taken ? ` Without your answer this is taken: ${taken}.` : parts.noDefault ? ` Without your answer: ${parts.noDefault}` : ""
  return `The deadline is ${by}, before that day.${then}`
}

export function NotYet({ question, owner, learn, closed = false }: { question: Question; owner: Owner; learn: Answers["learn"]; closed?: boolean }) {
  const { time } = useFormats()
  const { item } = question
  const { key } = item
  /** The row a new reminder replaces; whether it still counts is another matter. */
  const reminder = owner.state?.later?.get(key)
  const set = owner.state ? reminding(owner.state).get(key) : undefined
  const asked = owner.state?.asked?.get(key)
  const request = asked?.request
  const now = useNow(60_000)
  const today = localDay(now)
  const [day, setDay] = useState("")
  const [text, setText] = useState("")
  const [busy, setBusy] = useState(false)
  const [said, setSaid] = useState<string | null>(null)
  // Kept for the viewer and the item until its outcome is known, whatever becomes of this form.
  const slot = `plangraph-ui.ask:${slotOf(owner.viewer.login!, key)}`
  const open: Kept | null = JSON.parse(readStored(slot) ?? "null")
  /** Nothing new is asked before that. */
  const held = busy || !!open

  const send = async (kept: Kept) => {
    const service = owner.service()
    const sending = { unsure: !!open, onUnknown: () => setSaid("Not confirmed yet") }
    writeStored(slot, JSON.stringify(kept))
    setBusy(true)
    setSaid("Saving…")
    const outcome = kept.kind === "later" ? await service.later(kept.request, sending) : await service.more(kept.request, sending)
    setBusy(false)
    if (outcome.kind === "unknown") return setSaid("Not confirmed yet")
    // The late reply of an earlier send leaves a newer request in its place.
    if (JSON.parse(readStored(slot) ?? "null")?.request.request_id === kept.request.request_id) dropStored(slot)
    // What was not saved goes back into its field, also into a form that was opened again.
    const words = kept.kind === "later" ? kept.request.day : kept.request.text
    if (words) (kept.kind === "later" ? setDay : setText)(outcome.kind === "saved" ? "" : words)
    if (outcome.kind === "refused") return setSaid(`Not saved: ${outcome.reason}`)
    if (!service.current()) return
    if (outcome.kind === "changed") learn(key, outcome.question)
    if (outcome.kind === "saved") {
      setSaid("Saved")
    } else {
      setSaid(outcome.kind === "changed" ? "The question has changed. Please read it again." : "Not saved: something else was saved meanwhile. Please try again.")
    }
    void owner.read(true)
  }
  const later = (on: string) => void send({ kind: "later", request: { request_id: crypto.randomUUID(), key, day: on, replaces: reminder?.seq ?? 0 } })
  /** An empty text takes the request back. */
  const more = async (words: string) => {
    const shown = await digest(item.shown)
    void send({ kind: "more", request: { request_id: crypto.randomUUID(), key, text: words, replaces: asked?.seq ?? 0, shown } })
  }
  const warning = passed(question, day)
  const reminded = !!set && set.day > today
  if (closed && !asked && !reminded && !said && !open) return null

  return (
    <div data-testid="not-yet" className="flex flex-col gap-4 border-t pt-3">
      <div className="flex flex-col gap-2">
        {reminded && (
          <div className="flex flex-wrap items-center gap-2">
            <p data-testid="reminder" className="text-sm">
              Reminder set for {set.day}.
            </p>
            <Button variant="outline" className="h-10" disabled={held} onClick={() => later("")}>
              Take it back
            </Button>
          </div>
        )}
        {!closed && (
          <div className="flex flex-wrap items-end gap-2">
            <label className="flex min-w-0 flex-col gap-1 text-sm font-medium">
              Later, remind me on
              <input type="date" min={today} value={(open?.kind === "later" && open.request.day) || day} disabled={held} onChange={(event) => setDay(event.target.value)} className={`${FIELD} h-10 py-1`} />
            </label>
            <Button variant="outline" className="h-10" disabled={held || !(day > today)} onClick={() => later(day)}>
              Set reminder
            </Button>
          </div>
        )}
        {warning && (
          <p data-testid="deadline-before" className="text-sm text-warn [overflow-wrap:anywhere]">
            {warning}
          </p>
        )}
      </div>
      <div className="flex flex-col gap-2">
        {asked && (
          <div className="flex flex-col gap-0.5">
            <p data-testid="asked" className="text-sm [overflow-wrap:anywhere]">
              {asked.unreadable && "You asked for more information; this page cannot read it."}
              {asked.withdrawn && "You took your question back. The agent may have read it already."}
              {request && (request.itemChanged === false ? `You asked for more information on ${time(request.at)}: ${request.text}` : "The text was changed since")}
            </p>
            {request && (
              <p data-testid="asked-way" className="text-xs text-muted-foreground [overflow-wrap:anywhere]">
                {requestLine(request, time)}
              </p>
            )}
            {request && (
              <Button variant="outline" className="mt-1 h-10 self-start" disabled={held} onClick={() => void more("")}>
                Take the question back
              </Button>
            )}
          </div>
        )}
        {!closed && (
          <>
            <label className="flex flex-col gap-1 text-sm font-medium">
              I need more information:
              <textarea rows={2} maxLength={TEXT_MAX} disabled={held} value={(open?.kind === "more" && open.request.text) || text} onChange={(event) => setText(event.target.value)} className={FIELD} />
            </label>
            <Button variant="outline" className="h-10 self-start" disabled={held || !text.trim()} onClick={() => void more(text)}>
              Ask
            </Button>
          </>
        )}
      </div>
      <p role="status" data-testid="not-yet-status" className="text-sm font-medium empty:hidden">
        {said ?? (open && "Not confirmed yet")}
      </p>
      {open && !busy && (
        <Button variant="outline" className="h-10 self-start" onClick={() => void send(open)}>
          Try again
        </Button>
      )}
    </div>
  )
}
