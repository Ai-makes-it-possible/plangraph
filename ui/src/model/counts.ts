import type { Item } from "@/data/plan"

/** Every item that is not cancelled is done, running (in work), waiting or missing. */
export interface Counts {
  open: number
  /** Of the open ones: for another item or for the owner. */
  waiting: number
  /** The other open ones. */
  missing: number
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

/** Work by hand; everything else of the owner's is a question. */
export const isTask = (item: Item) => item.wait === "task" || item.kind === "operator_task"

export const hasOptions = (item: Item) => (item.choices?.options.length ?? 0) >= 2

/** A task that can be done now: not yet in review, and nothing it depends on is unfinished. */
const isReady = (item: Item) => isTask(item) && item.waitsOn === null && (item.state === "open" || item.state === "claimed")

/**
 * Something is asked of the owner: options to choose from, or a task that can be done now. A decision record takes
 * no answer in the service.
 */
export const waitsForOwner = (item: Item) => isOwners(item) && item.kind !== "decision" && (hasOptions(item) || isReady(item))

/** Asked, or open and the owner's without anything asked yet: what the count and the details call waiting for the owner. */
export const waitsOnOwner = (item: Item) => waitsForOwner(item) || (item.state === "open" && isOwners(item))

export const noCounts = (): Counts => ({ open: 0, waiting: 0, missing: 0, running: 0, done: 0, total: 0, needs: 0 })

export function count(into: Counts, item: Item) {
  if (item.state === "cancelled") return
  into.total++
  if (waitsForOwner(item)) into.needs++
  if (item.state === "done") into.done++
  else if (item.state !== "open") into.running++
  else {
    into.open++
    if (item.waitsOn !== null || waitsOnOwner(item)) into.waiting++
    else into.missing++
  }
}

/** Every item of it is done; cancelled ones are not counted. */
export const isFinished = ({ done, total }: Counts) => done === total

/** Never 100 while something is left; null without items. */
export function percentDone({ done, total }: Counts): number | null {
  return total ? Math.min(Math.round((done / total) * 100), done < total ? 99 : 100) : null
}
