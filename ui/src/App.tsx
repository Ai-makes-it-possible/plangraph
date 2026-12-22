import { useEffect, useMemo } from "react"
import { noGroups, phaseKey, projectName, resolvePhase, type GroupsFile } from "@/data/groups"
import type { Item } from "@/data/plan"
import { useData } from "@/data/useData"
import { navigate, parseHash, projectRoute, redirect, useHash, type Route } from "@/lib/route"
import { jumpTo } from "@/model/jump"
import { OTHER, OTHER_NAME } from "@/model/tree"
import { NowPage } from "@/pages/NowPage"
import { ProjectList } from "@/pages/ProjectList"
import { ProjectPage } from "@/pages/ProjectPage"
import { PullsPage } from "@/pages/PullsPage"
import { Note } from "@/shell/Note"
import { Search } from "@/shell/Search"
import { Shell, type Crumb } from "@/shell/Shell"

/** Projects › project › group › phase › item; every part but the last is a link. */
function pathOf(route: Route, groups: GroupsFile): Crumb[] {
  if (route.page === "now") return [{ label: "Now" }]
  if (route.page === "pulls") return [{ label: "Pull requests" }]
  const path: Crumb[] = [{ label: "Projects", route: { page: "projects" } }]
  if (route.page === "project") {
    const { project, phase, item } = route
    path.push({ label: projectName(groups, project), route: projectRoute(project) })
    const group = phase !== null ? (groups.phases.get(phaseKey(project, phase)) ?? OTHER) : route.open.length === 1 ? route.open[0]! : null
    if (group !== null) {
      const label = group === OTHER ? OTHER_NAME : (groups.groups.find((g) => g.id === group)?.name ?? OTHER_NAME)
      path.push({ label, route: projectRoute(project, { open: [group] }) })
    }
    if (phase !== null) path.push({ label: phase, route: projectRoute(project, { open: [group!], phase }) })
    if (item !== null) path.push({ label: item })
  }
  delete path.at(-1)!.route
  return path
}

const NO_ITEMS: Item[] = []

export function App() {
  const hash = useHash()
  const data = useData()
  const plan = data.plan?.ok ? data.plan.data : null
  const groups = useMemo(() => (data.groups?.ok ? data.groups.data : noGroups()), [data.groups])
  const route = useMemo(() => {
    const asked = parseHash(hash)
    // An old phase name of an address opens the box that holds it now.
    if (asked.page !== "project" || asked.phase === null) return asked
    return { ...asked, phase: resolvePhase(groups, asked.project, asked.phase) }
  }, [hash, groups])
  // Hidden projects are not searched.
  const searched = useMemo(() => plan?.items.filter((i) => !groups.projects.get(i.project)?.hidden) ?? NO_ITEMS, [plan, groups])
  // The old page's address becomes the address of the item in its project.
  const oldKey = route.page === "item" ? route.key : null
  useEffect(() => {
    if (oldKey === null || !plan || !data.groups) return
    const item = plan.items.find((i) => i.key === oldKey)
    if (item) redirect(jumpTo(item, groups, { page: "projects" }))
  }, [oldKey, plan, data.groups])
  const pulls = data.pulls?.ok ? data.pulls.data : null
  return (
    <Shell
      route={route}
      path={pathOf(route, groups)}
      generated={plan?.generated ?? null}
      headSeq={plan?.headSeq ?? null}
      search={
        <Search
          items={searched}
          nameOf={(project) => projectName(groups, project)}
          project={route.page === "project" ? route.project : null}
          pick={(item) => navigate(jumpTo(item, groups, route))}
        />
      }
    >
      {!data.plan || !data.groups ? (
        <Note>Loading the plan…</Note>
      ) : !data.plan.ok ? (
        <Note>{data.plan.reason === "missing" ? "No data about the plan yet." : "The plan file could not be read."}</Note>
      ) : (
        <div className="flex h-full flex-col">
          {!data.groups.ok && <GroupsNote reason={data.groups.reason} />}
          {data.plan.data.unreadable > 0 && <Note>{data.plan.data.unreadable} entries of the plan could not be read and are not shown.</Note>}
          <div className="min-h-0 flex-1 overflow-auto">
          {route.page === "project" ? (
            <ProjectPage key={route.project} items={data.plan.data.items} groups={groups} route={route} pulls={pulls} />
          ) : route.page === "now" ? (
            <NowPage plan={data.plan.data} agents={data.agents} groups={groups} />
          ) : route.page === "pulls" ? (
            <PullsPage pulls={data.pulls} items={data.plan.data.items} groups={groups} />
          ) : route.page === "item" ? (
            !data.plan.data.items.some((i) => i.key === route.key) && <Note>There is no item {route.key} in the plan.</Note>
          ) : (
            <ProjectList items={data.plan.data.items} groups={groups} />
          )}
          </div>
        </div>
      )}
    </Shell>
  )
}

function GroupsNote({ reason }: { reason: "missing" | "broken" }) {
  return (
    <p data-testid="groups-note" className="border-b bg-muted/50 px-3 py-1.5 text-xs text-muted-foreground sm:px-4">
      {reason === "missing" ? "No data about groups yet" : "The groups file could not be read"}: every phase stands in “{OTHER_NAME}”.
    </p>
  )
}
