import { projectName, type GroupsFile } from "@/data/groups"
import type { Item } from "@/data/plan"
import type { DeploymentCounts, DeploymentStatus } from "@/data/deployment"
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

export const DEPLOYMENT_WORDS: Record<DeploymentStatus, string> = {
  pending: "Merged",
  deployed: "In production",
  nothing_to_deploy: "Nothing to install",
  unknown: "Not known",
}

/** A partial tally can report installations already seen, while unknown items stay visible. */
export function deployedText(progress: DeploymentCounts | undefined, done: number) {
  if (!progress || progress.done !== done || (done > 0 && progress.unknown === done)) return { label: "Not known" }
  const { deployed, merged, nothing_to_deploy, unknown } = progress
  const label = unknown === 0 ? String(deployed) : deployed > 0 ? `${deployed} recorded` : "Not known"
  const summary = [
    ...(deployed > 0 || unknown === 0 ? [`${deployed} in production`] : []),
    `${merged} merged`,
    `${nothing_to_deploy} nothing to install`,
    ...(unknown ? [`${unknown} not known`] : []),
  ].join(" · ")
  return { label, summary }
}

/** Hidden projects are left out unless the whole order is wanted. */
export function projectRows(items: Item[], groups: GroupsFile, withHidden = false): ProjectRow[] {
  const rows = new Map<string, ProjectRow>()
  for (const item of items) {
    const setting = groups.projects.get(item.project)
    if (setting?.hidden && !withHidden) continue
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

/** A saved order first and the rest by the name shown; without one, the order of groups.json, then most open items, then name. */
export function orderRows(rows: ProjectRow[], saved: string[] | null, groups: GroupsFile): ProjectRow[] {
  const place = new Map(saved?.map((name, i) => [name, i]))
  const rank = (name: string) => place.get(name) ?? place.size
  const given = (name: string) => groups.projects.get(name)?.order ?? Number.MAX_SAFE_INTEGER
  return [...rows].sort((a, b) =>
    saved
      ? rank(a.name) - rank(b.name) || a.label.localeCompare(b.label)
      : given(a.name) - given(b.name) || b.open - a.open || a.label.localeCompare(b.label),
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
