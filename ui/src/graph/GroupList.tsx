import { ChevronDown, ChevronRight } from "lucide-react"
import { useLayoutEffect, useRef } from "react"
import { countsText, Progress } from "@/components/Progress"
import { useFormats } from "@/lib/locale"
import { liftFor } from "@/model/view"
import type { PhaseNode, Tree } from "@/model/tree"
import { isFinished } from "@/model/counts"
import { finishedText, Needs } from "./nodes"

/** The groups as a list: on the phone, and when no graph can be drawn. */
export function GroupList({
  tree,
  open,
  unfolded,
  selected,
  toggle,
  toggleFinished,
  openPhase,
}: {
  tree: Tree
  open: Set<string>
  unfolded: ReadonlySet<string>
  selected: string | null
  toggle: (group: string) => void
  toggleFinished: (group: string) => void
  openPhase: (phase: PhaseNode) => void
}) {
  const { number } = useFormats()
  const list = useRef<HTMLUListElement>(null)
  const before = useRef<string[]>([])
  const tapped = useRef(false)
  /** The group whose finished phases the reader has just asked for. */
  const asked = useRef<string | null>(null)
  // The group just opened, by tap or address, stands at the top of the list; so does the last
  // open one after Back has closed another.
  useLayoutEffect(() => {
    const now = [...open]
    const added = now.filter((id) => !before.current.includes(id))
    const removed = before.current.some((id) => !open.has(id))
    const target = added.at(-1) ?? (removed && !tapped.current ? now.at(-1) : undefined)
    before.current = now
    tapped.current = false
    if (target !== undefined) list.current?.querySelector(`[data-item="${CSS.escape(target)}"]`)?.scrollIntoView({ block: "start" })
  }, [open])

  // Opened finished phases stand below their line; the list moves up as far as it takes to show them.
  useLayoutEffect(() => {
    const id = asked.current
    asked.current = null
    if (id === null || !unfolded.has(id)) return
    const fold = list.current?.querySelector(`[data-testid="finished-fold"][data-group="${CSS.escape(id)}"]`)
    const last = fold?.closest("ul")?.lastElementChild
    const frame = list.current?.parentElement
    if (!fold || !last || !frame) return
    const { top, bottom } = frame.getBoundingClientRect()
    frame.scrollBy(0, liftFor(fold.getBoundingClientRect().top, last.getBoundingClientRect().bottom, top + 8, bottom - 8))
  }, [unfolded])

  const row = (phase: PhaseNode) => (
    <li key={phase.name}>
      <button
        type="button"
        data-testid="phase-row"
        data-phase={phase.name}
        aria-pressed={selected === phase.name}
        title={phase.full ?? undefined}
        onClick={() => openPhase(phase)}
        className={`flex min-h-12 w-full flex-col gap-0.5 rounded-lg border bg-card px-3 py-2 text-left outline-none focus-visible:ring-[3px] focus-visible:ring-ring ${isFinished(phase.counts) ? "opacity-70" : ""}`}
      >
        <span className="flex w-full items-center justify-between gap-2">
          <span className={`min-w-0 text-sm break-all ${phase.title ? "font-mono text-muted-foreground" : "font-semibold"}`}>{phase.label}</span>
          <Needs count={phase.counts.needs} short />
        </span>
        {phase.title && (
          <span data-testid="phase-title" className="line-clamp-2 text-sm font-semibold break-words">
            {phase.title}
          </span>
        )}
        <span className="text-sm text-muted-foreground">{countsText(phase.counts, number)}</span>
        <Progress counts={phase.counts} label={`${phase.label}: share done`} />
      </button>
    </li>
  )

  const phasesOf = (group: Tree["groups"][number]) => {
    const finished = group.phases.filter((p) => isFinished(p.counts))
    const shown = unfolded.has(group.id)
    return (
      <ul className="flex flex-col gap-1.5 px-2 pb-2">
        {group.phases.filter((p) => !isFinished(p.counts)).map(row)}
        {finished.length > 0 && (
          <li>
            <button
              type="button"
              data-testid="finished-fold"
              data-group={group.id}
              aria-expanded={shown}
              onClick={() => {
                asked.current = group.id
                toggleFinished(group.id)
              }}
              className="flex min-h-12 w-full items-center gap-2 rounded-lg border bg-card px-3 py-2 text-left text-sm text-muted-foreground outline-none focus-visible:ring-[3px] focus-visible:ring-ring"
            >
              {shown ? <ChevronDown className="size-4 shrink-0" aria-hidden /> : <ChevronRight className="size-4 shrink-0" aria-hidden />}
              {finishedText(finished.length, number)}
            </button>
          </li>
        )}
        {shown && finished.map(row)}
      </ul>
    )
  }

  return (
    // Room below, so that the last group can reach the top as well.
    <ul ref={list} data-testid="group-list" className={`mx-auto flex w-full max-w-2xl flex-col gap-2.5 p-3 ${open.size ? "pb-[75dvh]" : ""}`}>
      {tree.groups.map((group) => (
        <li key={group.id} data-item={group.id} data-hue={group.hue} className="hue-area scroll-mt-2 rounded-xl">
          <button
            type="button"
            data-testid="group-row"
            data-group={group.id}
            title={group.longName ?? undefined}
            aria-description={group.longName ?? undefined}
            aria-expanded={open.has(group.id)}
            onClick={() => {
              tapped.current = true
              toggle(group.id)
            }}
            className={`hue-head flex w-full flex-col gap-1.5 rounded-xl px-3 py-2.5 text-left outline-none focus-visible:ring-[3px] focus-visible:ring-ring ${isFinished(group.counts) ? "opacity-70" : ""}`}
          >
            <span className="flex w-full items-center gap-2">
              {open.has(group.id) ? <ChevronDown className="size-4 shrink-0" aria-hidden /> : <ChevronRight className="size-4 shrink-0" aria-hidden />}
              <span data-testid="group-name" className="min-w-0 flex-1 text-base font-bold break-words">
                {group.name}
              </span>
            </span>
            <span className="flex w-full flex-wrap items-center justify-between gap-x-2 gap-y-1 text-sm text-muted-foreground">
              {countsText(group.counts, number)}
              <Needs count={group.counts.needs} />
            </span>
            <Progress counts={group.counts} label={`${group.name}: share done`} number />
          </button>
          {open.has(group.id) && phasesOf(group)}
        </li>
      ))}
    </ul>
  )
}
