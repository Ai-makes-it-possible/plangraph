import { ChevronDown, ChevronRight } from "lucide-react"
import { Progress } from "@/components/Progress"
import type { PhaseNode, Tree } from "@/model/tree"
import { countsText, Needs, quiet } from "./nodes"

/** The groups as a list: on the phone, and when no graph can be drawn. */
export function GroupList({
  tree,
  open,
  selected,
  toggle,
  openPhase,
}: {
  tree: Tree
  open: Set<string>
  selected: string | null
  toggle: (group: string) => void
  openPhase: (phase: PhaseNode) => void
}) {
  return (
    <ul data-testid="group-list" className="mx-auto flex w-full max-w-2xl flex-col gap-2.5 p-3">
      {tree.groups.map((group) => (
        <li key={group.id} data-hue={group.hue} className="hue-area rounded-xl">
          <button
            type="button"
            data-testid="group-row"
            data-group={group.id}
            aria-expanded={open.has(group.id)}
            onClick={() => toggle(group.id)}
            className={`hue-head flex w-full flex-col gap-1.5 rounded-xl px-3 py-2.5 text-left outline-none focus-visible:ring-[3px] focus-visible:ring-ring ${quiet(group.counts) ? "opacity-70" : ""}`}
          >
            <span className="flex w-full items-center gap-2">
              {open.has(group.id) ? <ChevronDown className="size-4 shrink-0" aria-hidden /> : <ChevronRight className="size-4 shrink-0" aria-hidden />}
              <span className="min-w-0 flex-1 text-base font-bold break-words">{group.name}</span>
            </span>
            <span className="flex w-full flex-wrap items-center justify-between gap-x-2 gap-y-1 text-sm text-muted-foreground">
              {countsText(group.counts)}
              <Needs count={group.counts.needs} />
            </span>
            <Progress counts={group.counts} label={`${group.name}: share done`} number />
          </button>
          {open.has(group.id) && (
            <ul className="flex flex-col gap-1.5 px-2 pb-2">
              {group.phases.map((phase) => (
                <li key={phase.name}>
                  <button
                    type="button"
                    data-testid="phase-row"
                    data-phase={phase.name}
                    aria-pressed={selected === phase.name}
                    onClick={() => openPhase(phase)}
                    className="flex min-h-12 w-full flex-col gap-0.5 rounded-lg border bg-card px-3 py-2 text-left outline-none focus-visible:ring-[3px] focus-visible:ring-ring"
                  >
                    <span className="flex w-full items-center justify-between gap-2">
                      <span className="min-w-0 truncate text-sm font-semibold">{phase.name}</span>
                      <Needs count={phase.counts.needs} short />
                    </span>
                    <span className="text-sm text-muted-foreground">{countsText(phase.counts)}</span>
                  </button>
                </li>
              ))}
            </ul>
          )}
        </li>
      ))}
    </ul>
  )
}
