import { chosenWords } from "@/data/owner"
import { timedWayLine, UNREADABLE } from "@/lib/format"
import { useFormats } from "@/lib/locale"
import { saysOnly, type Past } from "@/model/history"

interface Props {
  past: Past
  /** In a row of a list a long text is cut. */
  short?: boolean
  /** The answer saved on the page stands elsewhere. */
  planOnly?: boolean
}

/** What was answered: what was saved on the page, and of what the plan holds only what says something else. */
export function PastAnswer({ past, short = false, planOnly = false }: Props) {
  const { time } = useFormats()
  const { saved, unreadable, answer, decision, note, by, recordedAt } = past
  const mine = saved ? chosenWords(saved) : null
  const other = (text: string | null) => (text && !(saved && saysOnly(saved, text)) ? text : null)
  const [held, noted] = [other(answer), other(note)]
  // The row names the time of the saved answer, so that of the plan's stands here.
  const when = saved && recordedAt ? time(recordedAt) : null
  const record = (
    <>
      {decision && ` (${decision})`}
      {by && <span className="text-muted-foreground">, recorded by {by}</span>}
      {when && <span className="text-muted-foreground">, {when}</span>}
    </>
  )
  // Words that only repeat the saved ones are left out; who recorded them and as what stays.
  const same = !!answer && !held && !!(decision || by || when)
  return (
    <span className="flex flex-col gap-1 text-sm [overflow-wrap:anywhere]">
      {mine !== null && !planOnly && <span>Your answer: {mine}</span>}
      {saved?.way && !planOnly && (
        <span data-testid="delivery" className="text-xs text-muted-foreground">
          {timedWayLine(saved, time)}
        </span>
      )}
      {unreadable && !planOnly && <span>{UNREADABLE}</span>}
      {held && (
        <span className={short ? "line-clamp-3" : "whitespace-pre-wrap"}>
          {saved || unreadable ? "The plan holds" : "Answer"}: {held}
          {record}
        </span>
      )}
      {same && <span>The plan holds the same{record}</span>}
      {noted && <span className={short ? "line-clamp-3" : "whitespace-pre-wrap"}>Note of the item: {noted}</span>}
      {!saved && !unreadable && !answer && !note && <span className="text-muted-foreground">The plan does not hold what was answered.</span>}
    </span>
  )
}
