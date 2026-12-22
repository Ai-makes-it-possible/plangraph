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

/** A question or a task that only the owner can do. */
export const waitsForOwner = (item: Item) =>
  item.waitsOnOperator && item.state !== "done" && item.state !== "cancelled" && item.kind !== "decision"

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
