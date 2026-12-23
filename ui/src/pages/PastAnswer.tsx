import { chosenWords } from "@/data/owner"
import { UNREADABLE } from "@/lib/format"
import type { Past } from "@/model/history"

interface Props {
  past: Past
  /** In a row of a list a long text is cut. */
  short?: boolean
  /** The answer saved on the page stands elsewhere. */
  planOnly?: boolean
}

/** What was answered, as far as the page and the plan hold it. */
export function PastAnswer({ past, short = false, planOnly = false }: Props) {
  const { saved, unreadable, answer, decision, note } = past
  return (
    <span className="flex flex-col gap-1 text-sm [overflow-wrap:anywhere]">
      {saved && !planOnly && <span>Your answer: {chosenWords(saved)}</span>}
      {unreadable && !planOnly && <span>{UNREADABLE}</span>}
      {answer && (
        <span className={short ? "line-clamp-3" : "whitespace-pre-wrap"}>
          Answer: {answer}
          {decision && ` (${decision})`}
        </span>
      )}
      {note && <span className={short ? "line-clamp-3" : "whitespace-pre-wrap"}>Note of the item: {note}</span>}
      {!saved && !unreadable && !answer && !note && <span className="text-muted-foreground">The plan does not hold what was answered.</span>}
    </span>
  )
}
