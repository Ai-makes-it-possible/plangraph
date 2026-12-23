import type { GroupsFile } from "@/data/groups"
import type { Order } from "@/data/owner"
import type { Item } from "@/data/plan"
import { orderRows, projectRows, reorder } from "./projects"

/** Every project in the order that a move changes and "Save" sends, drawn or not. */
export function fullOrder(items: Item[], groups: GroupsFile, order: Order | null): string[] {
  const all = projectRows(items, groups, true)
  const saved = order !== null && order.seq > 0
  const listed = saved ? order.order : orderRows(all, null, groups).map((r) => r.name)
  const known = new Set(listed)
  // What a saved order lacks follows by the name shown; what only the start value names is kept at the end.
  const rest = saved ? [...all].sort((a, b) => a.label.localeCompare(b.label)).map((r) => r.name) : (order?.order ?? [])
  return [...listed, ...rest.filter((name) => !known.has(name))]
}

/** `full` with `name` moved past its drawn neighbour above or below; unchanged at an end. */
export function step(full: string[], drawn: string[], name: string, by: -1 | 1): string[] {
  const at = drawn.indexOf(name)
  const target = at < 0 ? undefined : drawn[at + by]
  return target === undefined ? full : reorder(full, name, target)
}
