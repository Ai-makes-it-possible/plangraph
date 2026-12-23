import { isRaw, need, num, str, table, type Raw } from "./check"

export interface Group {
  id: string
  /** Short; what the page shows. */
  name: string
  /** For the tooltip and the accessible description. */
  longName: string | null
  order: number
}

export interface ProjectSetting {
  order: number | null
  /** The name to show instead of the key. */
  name: string | null
  /** Left out of the list, the search and the counts. */
  hidden: boolean
  /** Stands with the finished projects even with open items. */
  finished: boolean
  /** Why the project is paused, "" without a reason; null while it is not. */
  paused: string | null
}

export interface GroupsFile {
  /** In the order of the file's `order` field. */
  groups: Group[]
  /** Group id by `phaseKey`. */
  phases: Map<string, string>
  /** By `phaseKey`, the phase with which this one is a single box. */
  aliases: Map<string, string>
  /** By `phaseKey`, the plain title of a phase. */
  titles: Map<string, string>
  /** Phase by item key; it wins over the item's own. */
  itemPhases: Map<string, string>
  /** Keys of the items that are not sorted into a group yet. */
  unsorted: Set<string>
  projects: Map<string, ProjectSetting>
  /** Entries that are skipped because they cannot be used. */
  unreadable: number
}

export const phaseKey = (project: string, phase: string) => JSON.stringify([project, phase])

export const noGroups = (): GroupsFile => ({
  groups: [],
  phases: new Map(),
  aliases: new Map(),
  titles: new Map(),
  itemPhases: new Map(),
  unsorted: new Set(),
  projects: new Map(),
  unreadable: 0,
})

export const projectName = (file: GroupsFile, project: string) => file.projects.get(project)?.name ?? project

/** The phase whose box holds this one. */
export const resolvePhase = (file: GroupsFile, project: string, phase: string) =>
  file.aliases.get(phaseKey(project, phase)) ?? phase

export function readGroups(value: unknown): GroupsFile {
  const file = need(value, "groups")
  if (file.schema !== 1) throw new Error("unknown schema")
  const result = noGroups()
  /** The entries of a table that can be used; the others are counted. */
  const entries = <T>(value: unknown, read: (entry: Raw) => T | null): T[] =>
    table(value).flatMap((entry) => {
      const found = isRaw(entry) ? read(entry) : null
      if (found === null) result.unreadable++
      return found === null ? [] : [found]
    })
  result.groups = entries(file.groups, (g) => {
    const id = str(g.id)
    const name = str(g.name)
    return id && name ? { id, name, longName: str(g.long_name), order: num(g.order) ?? Number.MAX_SAFE_INTEGER } : null
  }).sort((a, b) => a.order - b.order || a.name.localeCompare(b.name))
  const known = new Set(result.groups.map((g) => g.id))
  const sameAs = new Map<string, { project: string; phase: string; target: string }>()
  entries(file.phases, (entry) => {
    const project = str(entry.project)
    const phase = str(entry.phase)
    const group = str(entry.group)
    if (!project || !phase || (group && !known.has(group))) return null
    if (group) result.phases.set(phaseKey(project, phase), group)
    const title = str(entry.title)
    if (title) result.titles.set(phaseKey(project, phase), title)
    const target = str(entry.same_as)
    if (target) sameAs.set(phaseKey(project, phase), { project, phase, target })
    return true
  })
  for (const [key, { project, phase, target }] of sameAs) {
    // Follow the chain to its end; a mapping that runs in a circle is broken.
    let end = target
    const seen = new Set([phase])
    for (let next; !seen.has(end) && (next = sameAs.get(phaseKey(project, end))); end = next.target) seen.add(end)
    if (seen.has(end)) {
      result.unreadable++
      continue
    }
    result.aliases.set(key, end)
    const group = result.phases.get(key)
    if (group && !result.phases.has(phaseKey(project, end))) result.phases.set(phaseKey(project, end), group)
  }
  entries(file.items, (entry) => {
    const key = str(entry.key)
    if (!key) return null
    const phase = str(entry.phase)
    if (phase) result.itemPhases.set(key, phase)
    if (entry.shown === "not-sorted-yet") result.unsorted.add(key)
    return true
  })
  entries(file.projects, (entry) => {
    const project = str(entry.project)
    if (!project) return null
    result.projects.set(project, {
      order: num(entry.order),
      name: str(entry.name),
      hidden: entry.hidden === true,
      finished: entry.finished === true,
      paused: typeof entry.paused === "string" ? entry.paused : entry.paused === true ? "" : null,
    })
    return true
  })
  return result
}
