import { ChevronDown, Hand, X } from "lucide-react"
import { Progress } from "@/components/Progress"
import type { Counts } from "@/model/counts"
import type { GroupNode, PhaseNode } from "@/model/tree"
import type { BoxView } from "./Canvas"

export const countsText = (c: Counts) => `${c.open} open · ${c.running} running · ${c.done} done`
export const quiet = (c: Counts) => c.open + c.running === 0

/** How many items wait for the owner; apart from their states. */
export function Needs({ count, short = false }: { count: number; short?: boolean }) {
  if (!count) return null
  return (
    <span
      data-testid="needs"
      title={`${count} ${count === 1 ? "item needs" : "items need"} the owner`}
      className="flex shrink-0 items-center gap-1 rounded-full bg-destructive/12 px-2 py-0.5 text-xs font-semibold whitespace-nowrap text-destructive"
    >
      <Hand className="size-3" aria-hidden />
      {count}
      <span className={short ? "sr-only" : undefined}> {count === 1 ? "needs" : "need"} the owner</span>
    </span>
  )
}

function Stat({ value, label, dot }: { value: number; label: string; dot: string }) {
  return (
    <span className="flex flex-col">
      <b className="text-xl leading-6 font-bold tabular-nums">{value}</b>
      <span className="flex items-center gap-1 text-xs text-muted-foreground">
        <span className={`size-1.5 rounded-full ${dot}`} />
        {label}
      </span>
    </span>
  )
}

export interface GroupData {
  group: GroupNode
  toggle: (group: string) => void
}

const GroupCard: BoxView = ({ id, data }) => {
  const { group, toggle } = data as unknown as GroupData
  const { counts } = group
  return (
    <button
      type="button"
      data-box={id}
      data-testid="group-node"
      data-group={group.id}
      data-hue={group.hue}
      data-quiet={quiet(counts) || undefined}
      aria-expanded={false}
      onClick={() => toggle(group.id)}
      className={`hue-card flex size-full cursor-pointer flex-col justify-between rounded-xl px-4 py-2.5 text-left outline-none focus-visible:ring-[3px] focus-visible:ring-ring ${quiet(counts) ? "opacity-70" : ""}`}
    >
      <span className="truncate text-lg leading-6 font-bold" title={group.name}>
        {group.name}
      </span>
      <span className="grid grid-cols-3 gap-2">
        <Stat value={counts.open} label="open" dot="bg-state-open" />
        <Stat value={counts.running} label="running" dot="bg-state-claimed" />
        <Stat value={counts.done} label="done" dot="bg-state-done" />
      </span>
      <span className="flex h-5 items-center gap-2">
        <Progress counts={counts} label={`${group.name}: share done`} number />
        <Needs count={counts.needs} short />
      </span>
    </button>
  )
}

const Area: BoxView = ({ id, data }) => {
  const { group, toggle } = data as unknown as GroupData
  return (
    <div data-hue={group.hue} data-testid="group-area" data-group={group.id} className="hue-area size-full rounded-2xl">
      <button
        type="button"
        data-box={id}
        aria-expanded
        aria-label={`Close group ${group.name}`}
        onClick={() => toggle(group.id)}
        className="hue-head flex h-11 w-full cursor-pointer items-center gap-2 rounded-t-2xl px-3 text-left outline-none focus-visible:ring-[3px] focus-visible:ring-ring"
      >
        <ChevronDown className="size-4 shrink-0" aria-hidden />
        <span className="min-w-0 truncate text-base font-bold">{group.name}</span>
        <span className="min-w-0 flex-1 truncate text-xs text-muted-foreground">{countsText(group.counts)}</span>
        <Needs count={group.counts.needs} short />
        <X className="size-4 shrink-0 text-muted-foreground" aria-hidden />
      </button>
    </div>
  )
}

export interface PhaseData {
  phase: PhaseNode
  hue: number
  selected: boolean
  open: (phase: PhaseNode) => void
}

const PhaseCard: BoxView = ({ id, data }) => {
  const { phase, hue, selected, open } = data as unknown as PhaseData
  const { counts } = phase
  return (
    <button
      type="button"
      data-box={id}
      data-testid="phase-node"
      data-phase={phase.name}
      data-hue={hue}
      aria-pressed={selected}
      onClick={() => open(phase)}
      className={`hue-phase flex size-full cursor-pointer flex-col justify-between rounded-lg bg-card py-2 pr-2.5 pl-3.5 text-left shadow-xs outline-none focus-visible:ring-[3px] focus-visible:ring-ring ${selected ? "ring-[3px] ring-ring" : ""} ${quiet(counts) ? "opacity-70" : ""}`}
    >
      <span className="flex items-center justify-between gap-1">
        <span className="min-w-0 truncate text-[15px] font-semibold" title={phase.name}>
          {phase.name}
        </span>
        <Needs count={counts.needs} short />
      </span>
      <span className="text-[13px] whitespace-nowrap text-muted-foreground">
        <b className="text-foreground">{counts.open}</b> open · <b className="text-foreground">{counts.running}</b> run ·{" "}
        <b className="text-foreground">{counts.done}</b> done
      </span>
      <Progress counts={counts} label={`${phase.name}: share done`} />
    </button>
  )
}

/** "group" is a node type of React Flow itself, with its own look, so a closed group is a "card". */
export const PHASE_VIEWS = { card: GroupCard, area: Area, phase: PhaseCard }
