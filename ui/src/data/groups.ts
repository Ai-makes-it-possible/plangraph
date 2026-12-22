import { list, need, num, raw, str } from "./check"

export interface Group {
  id: string
  name: string
  order: number
}

export interface ProjectSetting {
  order: number | null
  /** Why the project is paused; null while it is not. */
  paused: string | null
}

export interface GroupsFile {
  /** In the order of the file's `order` field. */
  groups: Group[]
  /** Group id by `phaseKey`. */
  phases: Map<string, string>
  /** Phase of items that have none, by item key. */
  itemPhases: Map<string, string>
  projects: Map<string, ProjectSetting>
}

export const phaseKey = (project: string, phase: string) => JSON.stringify([project, phase])

export const noGroups = (): GroupsFile => ({ groups: [], phases: new Map(), itemPhases: new Map(), projects: new Map() })

export function readGroups(value: unknown): GroupsFile {
  const file = need(value, "groups")
  if (file.schema !== 1) throw new Error("unknown schema")
  const result = noGroups()
  result.groups = list(file.groups)
    .map(raw)
    .flatMap((g) => {
      const id = str(g.id)
      const name = str(g.name)
      return id && name ? { id, name, order: num(g.order) ?? Number.MAX_SAFE_INTEGER } : []
    })
    .sort((a, b) => a.order - b.order || a.name.localeCompare(b.name))
  const known = new Set(result.groups.map((g) => g.id))
  for (const entry of list(file.phases).map(raw)) {
    const project = str(entry.project)
    const phase = str(entry.phase)
    const group = str(entry.group)
    if (project && phase && group && known.has(group)) result.phases.set(phaseKey(project, phase), group)
  }
  for (const entry of list(file.items).map(raw)) {
    const key = str(entry.key)
    const phase = str(entry.phase)
    if (key && phase) result.itemPhases.set(key, phase)
  }
  for (const entry of list(file.projects).map(raw)) {
    const project = str(entry.project)
    if (project) result.projects.set(project, { order: num(entry.order), paused: str(entry.paused) })
  }
  return result
}
