import { useMemo } from "react"
import { useData } from "@/data/useData"
import { plural } from "@/lib/format"
import { parseHash, useHash, type Route } from "@/lib/route"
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
  return (
    <Shell route={route} path={pathOf(route)} generated={plan?.generated ?? null} headSeq={plan?.headSeq ?? null}>
      {!data.plan ? (
        <Note>Loading the plan…</Note>
      ) : !data.plan.ok ? (
        <Note>{data.plan.reason === "missing" ? "No data about the plan yet." : "The plan file could not be read."}</Note>
      ) : (
        <Note>{plural(data.plan.data.items.length, "item")} in the plan.</Note>
      )}
    </Shell>
  )
}
