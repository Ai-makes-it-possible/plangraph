import { Hand } from "lucide-react"
import type { ReactNode } from "react"
import type { Counts } from "@/model/counts"
import { PARTS } from "@/components/Progress"

/** What the signs mean, in words, each state with its number in the project; `bar` stands last. */
export function Legend({ counts, bar }: { counts: Counts; bar: ReactNode }) {
  return (
    <ul data-testid="legend" aria-label="Counts and legend" className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground">
      {PARTS.map(([key, word, dot]) => (
        <li key={key} className="flex items-center gap-1">
          <span className={`size-2 rounded-full ${dot}`} />
          <b className="text-sm text-foreground tabular-nums">{counts[key]}</b> {word}
        </li>
      ))}
      <li className="flex items-center gap-1">
        <Hand className="size-3.5 text-destructive" aria-hidden /> waits for the owner
      </li>
      <li className="flex min-w-32 flex-1 sm:w-40 sm:flex-none">{bar}</li>
    </ul>
  )
}
