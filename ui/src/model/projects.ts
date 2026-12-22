import { projectName, type GroupsFile } from "@/data/groups"
import type { Item } from "@/data/plan"
import { count, noCounts, type Counts } from "./counts"

export interface ProjectRow extends Counts {
  /** The key of the project. */
  name: string
  /** What the page calls it. */
  label: string
  /** Highest priority of the open items. */
  priority: number | null
  paused: string | null
  /** Nothing open and nothing running. */
  finished: boolean
}

export function projectRows(items: Item[], groups: GroupsFile): ProjectRow[] {
  const rows = new Map<string, ProjectRow>()
  for (const item of items) {
    const setting = groups.projects.get(item.project)
    if (setting?.hidden) continue
    let row = rows.get(item.project)
    if (!row) {
      const paused = setting?.paused ?? null
      row = { name: item.project, label: projectName(groups, item.project), ...noCounts(), priority: null, paused, finished: true }
      rows.set(item.project, row)
    }
    count(row, item)
    if (item.state === "open" && item.priority !== null) row.priority = Math.max(row.priority ?? item.priority, item.priority)
  }
  for (const row of rows.values()) row.finished = groups.projects.get(row.name)?.finished === true || row.open + row.running === 0
  return [...rows.values()]
}

/** The stored order first; then the order of groups.json; then most open items, then name. */
export function orderRows(rows: ProjectRow[], stored: string[], groups: GroupsFile): ProjectRow[] {
  const mine = new Map(stored.map((name, i) => [name, i]))
  const given = (name: string) => groups.projects.get(name)?.order ?? Number.MAX_SAFE_INTEGER
  return [...rows].sort(
    (a, b) =>
      (mine.get(a.name) ?? stored.length) - (mine.get(b.name) ?? stored.length) ||
      given(a.name) - given(b.name) ||
      b.open - a.open ||
      a.label.localeCompare(b.label),
  )
}

/** Puts `name` on the far side of `target`, seen from where it was. */
export function reorder(names: string[], name: string, target: string): string[] {
  const from = names.indexOf(name)
  const to = names.indexOf(target)
  if (from < 0 || to < 0 || from === to) return names
  const next = names.filter((n) => n !== name)
  next.splice(to, 0, name)
  return next
}
