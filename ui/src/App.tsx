import { useMemo } from "react"
import { noGroups } from "@/data/groups"
import { useData } from "@/data/useData"
import { parseHash, useHash, type Route } from "@/lib/route"
import { ProjectList } from "@/pages/ProjectList"
import { Note } from "@/shell/Note"
import { Shell, type Crumb } from "@/shell/Shell"

function pathOf(route: Route): Crumb[] {
  if (route.page === "now") return [{ label: "Now" }]
  if (route.page === "pulls") return [{ label: "Pull requests" }]
  return [{ label: "Projects" }]
}

export function App() {
  const hash = useHash()
  const route = useMemo(() => parseHash(hash), [hash])
  const data = useData()
  const plan = data.plan?.ok ? data.plan.data : null
  const groups = useMemo(() => (data.groups?.ok ? data.groups.data : noGroups()), [data.groups])
  return (
    <Shell route={route} path={pathOf(route)} generated={plan?.generated ?? null} headSeq={plan?.headSeq ?? null}>
      {!data.plan || !data.groups ? (
        <Note>Loading the plan…</Note>
      ) : !data.plan.ok ? (
        <Note>{data.plan.reason === "missing" ? "No data about the plan yet." : "The plan file could not be read."}</Note>
      ) : (
        <>
          {!data.groups.ok && <GroupsNote reason={data.groups.reason} />}
          {data.plan.data.unreadable > 0 && <Note>{data.plan.data.unreadable} entries of the plan could not be read and are not shown.</Note>}
          <ProjectList items={data.plan.data.items} groups={groups} />
        </>
      )}
    </Shell>
  )
}

function GroupsNote({ reason }: { reason: "missing" | "broken" }) {
  return (
    <p data-testid="groups-note" className="border-b bg-muted/50 px-3 py-1.5 text-xs text-muted-foreground sm:px-4">
      {reason === "missing" ? "No data about groups yet" : "The groups file could not be read"}: every phase stands in “Other”.
    </p>
  )
}
