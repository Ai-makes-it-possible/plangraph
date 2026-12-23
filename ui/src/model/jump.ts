import type { GroupsFile } from "@/data/groups"
import type { Item } from "@/data/plan"
import { projectRoute, type ProjectRoute, type Route } from "@/lib/route"
import { groupsOnly, placeOf } from "./tree"

/** The address that shows an item: its group and phase open and the item marked. */
export function jumpTo(item: Item, groups: GroupsFile, from: Route): ProjectRoute {
  const { group, phase } = placeOf(item, groups)
  const here = from.page === "project" && from.project === item.project ? from : null
  const open = groupsOnly(here?.open ?? [], groups)
  // The finished phases that the reader has opened stay open.
  const kept = here?.unfolded ? { unfolded: groupsOnly(here.unfolded, groups) } : {}
  // A cancelled item has no box, so only the item itself is addressed.
  if (item.state === "cancelled") return projectRoute(item.project, { open, ...kept, item: item.id })
  return projectRoute(item.project, { open: [...new Set([...open, group])], ...kept, phase, item: item.id })
}
