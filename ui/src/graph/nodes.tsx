import { ChevronDown, ChevronRight, Hand, X } from "lucide-react"
import { useId } from "react"
import { countsText, PARTS, Progress } from "@/components/Progress"
import { useFormats } from "@/lib/locale"
import { isFinished, type Counts } from "@/model/counts"
import type { GroupNode, PhaseNode } from "@/model/tree"
import type { BoxView } from "./Canvas"

const waitText = (n: number) => `${n === 1 ? "waits" : "wait"} for the owner`

/** A group's counts as its button says them. */
const said = (c: Counts, number: (value: number) => string) =>
  `${countsText(c, number)}${c.needs ? `, ${number(c.needs)} ${waitText(c.needs)}` : ""}`

export const finishedText = (n: number, number: (value: number) => string = String) =>
  `${number(n)} finished ${n === 1 ? "phase" : "phases"}`

/** How many items wait for the owner; apart from their states. */
export function Needs({ count, short = false }: { count: number; short?: boolean }) {
  const { number } = useFormats()
  if (!count) return null
  return (
    <span
      data-testid="needs"
      title={`${number(count)} ${count === 1 ? "item" : "items"} ${waitText(count)}`}
      className="relative flex shrink-0 items-center gap-1 rounded-full bg-destructive/12 px-2 py-0.5 text-sm font-semibold whitespace-nowrap text-destructive"
    >
      <Hand className="size-3" aria-hidden />
      {number(count)}
      <span className={short ? "sr-only" : undefined}> {waitText(count)}</span>
    </span>
  )
}

function Stat({ value, label, dot }: { value: number; label: string; dot: string }) {
  const { number } = useFormats()
  return (
    <span className="flex flex-col">
      <b className="text-xl leading-6 font-bold tabular-nums">{number(value)}</b>
      <span className="flex items-center gap-0.5 text-sm whitespace-nowrap text-muted-foreground">
        <span className={`size-1.5 shrink-0 rounded-full ${dot}`} />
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
  const { number } = useFormats()
  const { group, toggle } = data as unknown as GroupData
  const { counts } = group
  const about = useId()
  return (
    <button
      type="button"
      data-box={id}
      data-testid="group-node"
      data-group={group.id}
      data-hue={group.hue}
      data-quiet={isFinished(counts) || undefined}
      title={group.longName ?? undefined}
      aria-label={`${group.name}: ${said(counts, number)}`}
      aria-describedby={group.longName ? about : undefined}
      aria-expanded={false}
      onClick={() => toggle(group.id)}
      className={`hue-card flex size-full cursor-pointer flex-col justify-between rounded-xl px-4 py-2.5 text-left outline-none focus-visible:ring-[3px] focus-visible:ring-ring ${isFinished(counts) ? "opacity-70" : ""}`}
    >
      {group.longName && (
        <span id={about} className="sr-only">
          {group.longName}
        </span>
      )}
      {/* Two lines for every name, so that the boxes are of one height. */}
      <span data-testid="group-name" className="h-12 text-lg leading-6 font-bold [overflow-wrap:anywhere]">
        {group.name}
      </span>
      <span className="grid grid-cols-[auto_auto_auto_auto] justify-between gap-1">
        {PARTS.map(([key, word, dot]) => (
          <Stat key={key} value={counts[key]} label={word} dot={dot} />
        ))}
      </span>
      <span className="flex h-6 items-center gap-2">
        <Progress counts={counts} label={`${group.name}: share done`} number />
        <Needs count={counts.needs} short />
      </span>
    </button>
  )
}

const Area: BoxView = ({ id, data }) => {
  const { number } = useFormats()
  const { group, toggle } = data as unknown as GroupData
  const about = useId()
  return (
    <div data-hue={group.hue} data-testid="group-area" data-group={group.id} className="hue-area size-full rounded-2xl">
      <button
        type="button"
        data-box={id}
        aria-expanded
        aria-label={`Close group ${group.name}: ${said(group.counts, number)}`}
        title={group.longName ?? undefined}
        aria-describedby={group.longName ? about : undefined}
        onClick={() => toggle(group.id)}
        className={`hue-head flex h-[80px] w-full cursor-pointer flex-col justify-center gap-0.5 rounded-t-2xl px-3 text-left outline-none focus-visible:ring-[3px] focus-visible:ring-ring ${isFinished(group.counts) ? "opacity-70" : ""}`}
      >
        <span className="flex w-full items-center gap-2">
          <ChevronDown className="size-4 shrink-0" aria-hidden />
          <span data-testid="group-name" className="line-clamp-1 min-w-0 flex-1 text-base leading-5 font-bold [overflow-wrap:anywhere]">
            {group.name}
          </span>
          <span className="flex w-16 shrink-0">
            <Progress counts={group.counts} label={`${group.name}: share done`} />
          </span>
          <X className="size-4 shrink-0 text-muted-foreground" aria-hidden />
        </span>
        <span className="flex w-full items-center justify-between gap-2">
          <span className="min-w-0 text-sm leading-5 text-muted-foreground">{countsText(group.counts, number)}</span>
          <Needs count={group.counts.needs} short />
        </span>
      </button>
      {group.longName && (
        <span id={about} className="sr-only">
          {group.longName}
        </span>
      )}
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
      title={phase.full ?? undefined}
      onClick={() => open(phase)}
      className={`hue-phase flex size-full cursor-pointer flex-col justify-between rounded-lg bg-card py-2 pr-2.5 pl-3.5 text-left shadow-xs outline-none focus-visible:ring-[3px] focus-visible:ring-ring ${selected ? "ring-[3px] ring-ring" : ""} ${isFinished(counts) ? "opacity-70" : ""}`}
    >
      <span className="flex items-center justify-between gap-1">
        <span
          title={phase.label}
          className={
            phase.title
              ? "min-w-0 truncate font-mono text-sm leading-5 text-muted-foreground"
              : "line-clamp-2 min-w-0 text-[15px] leading-5 font-semibold break-all"
          }
        >
          {phase.label}
        </span>
        <Needs count={counts.needs} short />
      </span>
      {phase.title && (
        <span data-testid="phase-title" title={phase.full ?? phase.title} className="line-clamp-2 text-[15px] leading-5 font-semibold [overflow-wrap:anywhere]">
          {phase.title}
        </span>
      )}
      <span className="grid grid-cols-2 gap-x-2 text-sm leading-4 whitespace-nowrap text-muted-foreground">
        {PARTS.map(([key, word]) => (
          <span key={key}>
            <b className="text-foreground">{counts[key]}</b> {word}
          </span>
        ))}
      </span>
      <Progress counts={counts} label={`${phase.label}: share done`} />
    </button>
  )
}

export interface FoldData {
  group: GroupNode
  finished: number
  unfolded: boolean
  toggle: (group: string) => void
}

const Fold: BoxView = ({ id, data }) => {
  const { number } = useFormats()
  const { group, finished, unfolded, toggle } = data as unknown as FoldData
  return (
    <button
      type="button"
      data-box={id}
      data-testid="finished-fold"
      data-group={group.id}
      data-hue={group.hue}
      aria-expanded={unfolded}
      onClick={() => toggle(group.id)}
      className="hue-phase flex size-full cursor-pointer items-center gap-2 rounded-lg bg-card pr-2.5 pl-3.5 text-left text-[15px] text-muted-foreground shadow-xs outline-none focus-visible:ring-[3px] focus-visible:ring-ring"
    >
      {unfolded ? <ChevronDown className="size-4 shrink-0" aria-hidden /> : <ChevronRight className="size-4 shrink-0" aria-hidden />}
      {finishedText(finished, number)}
    </button>
  )
}

/** "group" is a node type of React Flow itself, with its own look, so a closed group is a "card". */
export const PHASE_VIEWS = { card: GroupCard, area: Area, phase: PhaseCard, fold: Fold }
