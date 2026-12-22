import type { Item } from "@/data/plan"
import { instant } from "@/lib/format"
import { linkId } from "./layout"

export const ITEM_LIMIT = 150
export const ITEM_SIZE = { width: 232, height: 76 }

const changed = (item: Item) => instant(item.updatedAt) || 0

/** Not done first, then highest priority, then most recently changed. */
export function listOrder(items: Item[]): Item[] {
  return [...items].sort(
    (a, b) =>
      Number(a.state === "done") - Number(b.state === "done") ||
      (b.priority ?? 0) - (a.priority ?? 0) ||
      changed(b) - changed(a) ||
      a.key.localeCompare(b.key),
  )
}

/** The part of a phase that is drawn as a graph. */
export function itemView(items: Item[], marked: string | null) {
  const ordered = listOrder(items)
  const shown = ordered.slice(0, ITEM_LIMIT)
  const wanted = marked === null ? undefined : ordered.find((i) => i.key === marked)
  if (wanted && !shown.includes(wanted)) shown[shown.length - 1] = wanted
  const keys = new Set(shown.map((i) => i.key))
  const links = shown.flatMap((item) =>
    [...new Set(item.dependsOn)]
      .filter((dep) => dep !== item.key && keys.has(dep))
      .map((dep) => ({ id: linkId(dep, item.key), source: dep, target: item.key, count: 1 })),
  )
  return { shown, links, hidden: items.length - shown.length }
}
