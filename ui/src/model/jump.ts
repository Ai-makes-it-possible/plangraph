import type { GroupsFile } from "@/data/groups"
import type { Item } from "@/data/plan"
import { projectRoute, type ProjectRoute, type Route } from "@/lib/route"
import { placeOf } from "./tree"

/** The address that shows an item: its group and phase open and the item marked. */
export function jumpTo(item: Item, groups: GroupsFile, from: Route): ProjectRoute {
  const { group, phase } = placeOf(item, groups)
  const open = from.page === "project" && from.project === item.project ? from.open : []
  // A cancelled item has no box, so only the item itself is addressed.
  if (item.state === "cancelled") return projectRoute(item.project, { open, item: item.id })
  return projectRoute(item.project, { open: [...new Set([...open, group])], phase, item: item.id })
}
