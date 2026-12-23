import type { Item } from "@/data/plan"

export interface Counts {
  open: number
  running: number
  done: number
  /** Without cancelled items. */
  total: number
  /** Items that wait for the owner. */
  needs: number
}

/** A rule is in force: nothing is asked, and nothing waits for it. */
export const isRule = (item: Item) => item.kind === "decision" && item.id.startsWith("RULE-")

export const isClosed = (item: Item) => item.state === "done" || item.state === "cancelled"

/** Marked as the owner's and unfinished, and no rule. */
export const isOwners = (item: Item) =>
  item.waitsOnOperator && !isClosed(item) && !isRule(item)

/** Something is asked of the owner: there are options to choose from. A decision record takes no answer in the service. */
export const waitsForOwner = (item: Item) => isOwners(item) && item.kind !== "decision" && (item.choices?.options.length ?? 0) >= 2

export const noCounts = (): Counts => ({ open: 0, running: 0, done: 0, total: 0, needs: 0 })

export function count(into: Counts, item: Item) {
  if (item.state === "cancelled") return
  into.total++
  if (waitsForOwner(item)) into.needs++
  if (item.state === "done") into.done++
  else {
    if (item.state === "open") into.open++
    else into.running++
  }
}

/** Never 100 while something is left; null without items. */
export function percentDone({ done, total }: Counts): number | null {
  return total ? Math.min(Math.round((done / total) * 100), done < total ? 99 : 100) : null
}
