import { phaseKey, resolvePhase, type GroupsFile } from "@/data/groups"
import type { Item } from "@/data/plan"
import type { ProjectRoute } from "@/lib/route"
import { count, isFinished, noCounts, type Counts } from "./counts"

export const NO_PHASE = "no phase"
/** The group of every phase that groups.json does not name, and of the items not sorted yet. */
export const OTHER = "other"
export const OTHER_NAME = "Not sorted yet"
/**
 * The box in that group for items whose own phase stands in another group. A phase of a file is
 * never empty, so no file can name this box.
 */
export const UNSORTED = ""
/** What the page writes for the name of a phase. */
export const phaseLabel = (phase: string) => (phase === UNSORTED ? "to be placed" : phase)
/** Number of group colours; "other" is grey. */
export const HUES = 10

export interface PhaseNode {
  /** What the address and the boxes call it. */
  name: string
  /** What the page writes for the name. */
  label: string
  /** The plain title of the groups file, else the title of the item of the phase's name. */
  title: string | null
  /** That item's title, where the plain one stands in its place. */
  full: string | null
  group: string
  counts: Counts
  /** Without cancelled items. */
  items: Item[]
}

export interface GroupNode {
  id: string
  name: string
  longName: string | null
  /** Place in the palette, by the group's order; -1 is grey, also for a finished group. */
  hue: number
  counts: Counts
  phases: PhaseNode[]
}

export interface Place {
  group: string
  phase: string
}

export interface Tree {
  project: string
  /** Of all items that are not cancelled. */
  counts: Counts
  /** The finished ones behind the others, "other" last. */
  groups: GroupNode[]
  /** The one home of each item that is not cancelled, by key. */
  place: Map<string, Place>
}

export function placeOf(item: Item, groups: GroupsFile): Place {
  const phase = resolvePhase(groups, item.project, groups.itemPhases.get(item.key) ?? item.track ?? NO_PHASE)
  const group = groups.phases.get(phaseKey(item.project, phase)) ?? OTHER
  if (group === OTHER || !groups.unsorted.has(item.key)) return { phase, group }
  return { phase: UNSORTED, group: OTHER }
}

/**
 * The address with only the groups that have phases in its project. Pages and links start from it,
 * so that no address that is written names another one.
 */
export function ofProject(route: ProjectRoute, items: Item[], file: GroupsFile): ProjectRoute {
  const has = new Set(items.filter((i) => i.project === route.project && i.state !== "cancelled").map((i) => placeOf(i, file).group))
  const kept = (ids: string[]) => ids.filter((id) => has.has(id))
  return { ...route, open: kept(route.open), ...(route.unfolded && { unfolded: kept(route.unfolded) }) }
}

/** What the page calls a phase; `own` is the title of the item of the phase's name. */
export function phaseTitle(file: GroupsFile, project: string, phase: string, own: string | undefined) {
  const plain = file.titles.get(phaseKey(project, phase))
  const item = phase === UNSORTED ? undefined : own
  return { title: plain ?? (item || null), full: plain && item && item !== plain ? item : null }
}

/** The plain title of the phase named like this item, or of the phase that name stands for. */
export const plainTitle = (file: GroupsFile, { project, id }: Pick<Item, "project" | "id">) =>
  file.titles.get(phaseKey(project, resolvePhase(file, project, id))) ?? null

export function buildTree(items: Item[], project: string, file: GroupsFile): Tree {
  const place = new Map<string, Place>()
  const byId = new Map<string, GroupNode>()
  const phases = new Map<string, PhaseNode>()
  const counts = noCounts()
  const given = file.groups
    .filter((g) => g.id !== OTHER)
    .map((g, i) => ({ id: g.id, name: g.name, longName: g.longName, hue: i % HUES }))
  given.push({ id: OTHER, name: OTHER_NAME, longName: null, hue: -1 })
  const titles = new Map(items.filter((i) => i.project === project).map((i) => [i.id, i.title]))
  for (const group of given) byId.set(group.id, { ...group, counts: noCounts(), phases: [] })
  for (const item of items) {
    if (item.project !== project || item.state === "cancelled") continue
    const home = placeOf(item, file)
    place.set(item.key, home)
    const group = byId.get(home.group)!
    let phase = phases.get(home.phase)
    if (!phase) {
      const named = phaseTitle(file, project, home.phase, titles.get(home.phase))
      phase = { name: home.phase, label: phaseLabel(home.phase), ...named, group: home.group, counts: noCounts(), items: [] }
      phases.set(home.phase, phase)
      group.phases.push(phase)
    }
    phase.items.push(item)
    count(phase.counts, item)
    count(group.counts, item)
    count(counts, item)
  }
  const used = [...byId.values()].filter((g) => g.phases.length > 0)
  for (const group of used) group.phases.sort((a, b) => a.label.localeCompare(b.label))
  const rank = (group: GroupNode) => (group.id === OTHER ? 2 : Number(isFinished(group.counts)))
  for (const group of used) if (rank(group) === 1) group.hue = -1
  used.sort((a, b) => rank(a) - rank(b))
  return { project, counts, groups: used, place }
}

/** The groups that are drawn: what no group holds is one list, not a box. */
export const boxedOf = (tree: Tree): Tree => ({ ...tree, groups: tree.groups.filter((g) => g.id !== OTHER) })

/** Everything that no group holds, as one list; null where there is nothing. */
export function unsortedOf(tree: Tree): PhaseNode | null {
  const other = tree.groups.find((g) => g.id === OTHER)
  if (!other) return null
  const items = other.phases.flatMap((p) => p.items)
  return { name: UNSORTED, label: OTHER_NAME, title: null, full: null, group: OTHER, counts: other.counts, items }
}
