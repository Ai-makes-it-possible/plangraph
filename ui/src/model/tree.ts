import { phaseKey, type GroupsFile } from "@/data/groups"
import type { Item } from "@/data/plan"
import { count, noCounts, type Counts } from "./counts"

export const NO_PHASE = "no phase"
/** The group of every phase that groups.json does not name. */
export const OTHER = "other"
/** Number of group colours; "other" is grey. */
export const HUES = 10

export interface PhaseNode {
  name: string
  group: string
  counts: Counts
  /** Without cancelled items. */
  items: Item[]
}

export interface GroupNode {
  id: string
  name: string
  /** Place in the palette, by the group's order; -1 is grey. */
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
  groups: GroupNode[]
  /** The one home of each item that is not cancelled, by key. */
  place: Map<string, Place>
}

export function placeOf(item: Item, groups: GroupsFile): Place {
  const phase = item.track ?? groups.itemPhases.get(item.key) ?? NO_PHASE
  return { phase, group: groups.phases.get(phaseKey(item.project, phase)) ?? OTHER }
}

export function buildTree(items: Item[], project: string, file: GroupsFile): Tree {
  const place = new Map<string, Place>()
  const byId = new Map<string, GroupNode>()
  const phases = new Map<string, PhaseNode>()
  const given = file.groups.map((g, i) => ({ id: g.id, name: g.name, hue: i % HUES }))
  if (!given.some((g) => g.id === OTHER)) given.push({ id: OTHER, name: "Other", hue: -1 })
  for (const group of given) byId.set(group.id, { ...group, counts: noCounts(), phases: [] })
  for (const item of items) {
    if (item.project !== project || item.state === "cancelled") continue
    const home = placeOf(item, file)
    place.set(item.key, home)
    const group = byId.get(home.group)!
    let phase = phases.get(home.phase)
    if (!phase) {
      phase = { name: home.phase, group: home.group, counts: noCounts(), items: [] }
      phases.set(home.phase, phase)
      group.phases.push(phase)
    }
    phase.items.push(item)
    count(phase.counts, item)
    count(group.counts, item)
  }
  const used = [...byId.values()].filter((g) => g.phases.length > 0)
  for (const group of used) group.phases.sort((a, b) => a.name.localeCompare(b.name))
  return { project, groups: used, place }
}
