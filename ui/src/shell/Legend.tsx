import { Hand } from "lucide-react"

/** What the signs mean, in words. */
export function Legend() {
  return (
    <ul data-testid="legend" aria-label="Legend" className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground">
      <li className="flex items-center gap-1">
        <Hand className="size-3.5 text-destructive" aria-hidden /> waits for the owner
      </li>
      {(
        [
          ["open", "bg-state-open"],
          ["running", "bg-state-claimed"],
          ["done", "bg-state-done"],
        ] as const
      ).map(([word, dot]) => (
        <li key={word} className="flex items-center gap-1">
          <span className={`size-2 rounded-full ${dot}`} /> {word}
        </li>
      ))}
    </ul>
  )
}
