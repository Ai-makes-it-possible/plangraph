import { hrefOf } from "@/lib/route"

const PARTS = [
  ["Open", false],
  ["History", true],
] as const

/** The two parts of the page Questions: what is open, and the past. */
export function Parts({ history }: { history: boolean }) {
  return (
    <nav aria-label="Parts" className="flex gap-1 self-start rounded-xl border p-1">
      {PARTS.map(([label, past]) => (
        <a
          key={label}
          href={hrefOf({ page: "questions", key: null, history: past })}
          aria-current={past === history ? "page" : undefined}
          className="flex min-h-10 min-w-20 items-center justify-center rounded-lg px-3 text-sm font-medium text-muted-foreground outline-none hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/50 aria-[current=page]:bg-muted aria-[current=page]:text-foreground"
        >
          {label}
        </a>
      ))}
    </nav>
  )
}
