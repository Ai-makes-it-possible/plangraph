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

/** The words alone: without case, punctuation, spaces and the quotation marks around them. */
const bare = (text: string) => text.toLowerCase().replace(/[\s.,;:!]+/g, " ").replace(/^[ \p{Quotation_Mark}]+|[ \p{Quotation_Mark}]+$/gu, "")

/** What was answered: what was saved on the page, and of what the plan holds only what says something else. */
export function PastAnswer({ past, short = false, planOnly = false }: Props) {
  const { saved, unreadable, answer, decision, note } = past
  const mine = saved ? chosenWords(saved) : null
  const other = (text: string | null) => (text && (mine === null || bare(text) !== bare(mine)) ? text : null)
  const [held, noted] = [other(answer), other(note)]
  return (
    <span className="flex flex-col gap-1 text-sm [overflow-wrap:anywhere]">
      {mine !== null && !planOnly && <span>Your answer: {mine}</span>}
      {unreadable && !planOnly && <span>{UNREADABLE}</span>}
      {held && (
        <span className={short ? "line-clamp-3" : "whitespace-pre-wrap"}>
          {saved || unreadable ? "The plan holds" : "Answer"}: {held}
          {decision && ` (${decision})`}
        </span>
      )}
      {noted && <span className={short ? "line-clamp-3" : "whitespace-pre-wrap"}>Note of the item: {noted}</span>}
      {!saved && !unreadable && !answer && !note && <span className="text-muted-foreground">The plan does not hold what was answered.</span>}
    </span>
  )
}
