import { useEffect, useRef } from "react"
import { X } from "lucide-react"
import { Button } from "@/components/ui/button"
import type { GroupsFile } from "@/data/groups"
import type { WishRow } from "@/model/wishes"
import { WishList } from "./WishList"

/** Overlay the project stage without changing its graph dimensions. */
export function ProjectWishes({ rows, groups, close }: {
  rows: WishRow[]; groups: GroupsFile; close: () => void
}) {
  const back = useRef<HTMLButtonElement>(null)
  useEffect(() => {
    back.current?.focus({ preventScroll: true })
    return () => document.getElementById("project-wishes-trigger")?.focus({ preventScroll: true })
  }, [])
  return (
    <aside aria-label="Project wishes" className="absolute inset-y-0 right-0 z-20 w-full overflow-y-auto border-l bg-background p-3 sm:w-[420px]">
      <div className="mb-2 flex items-center justify-between gap-2">
        <h2 className="text-base font-semibold">Wishes</h2>
        <Button ref={back} variant="ghost" className="h-10" onClick={close}><X aria-hidden /> Close wishes</Button>
      </div>
      <WishList rows={rows} groups={groups} />
    </aside>
  )
}
