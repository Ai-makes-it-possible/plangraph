import { useEffect, useState, type ComponentType, type ReactNode } from "react"
import { Button } from "@/components/ui/button"
import { Note } from "./Note"

/** Loads the whole page anew, from the release that is there now. */
export function LoadAgain() {
  return (
    <Button variant="outline" className="mt-2 h-10 text-foreground" onClick={() => location.reload()}>
      Load again
    </Button>
  )
}

/** What stands where the script of a part could not be had. A browser may keep a failed load, so the way out is to load the whole page again. */
export function Unloaded({ what }: { what: "page" | "graph" }) {
  return (
    <div role="alert" className="flex flex-col items-start p-4 text-sm text-muted-foreground sm:p-6">
      <p>This {what} could not be loaded. A newer release may have replaced it.</p>
      <LoadAgain />
    </div>
  )
}

/**
 * A part of the app whose script is loaded when it is first drawn; after that it stands at once.
 * React's own `lazy` is not used: it holds a loaded part back until a timer has run.
 */
export function lazyPart<P extends object>(load: () => Promise<ComponentType<P>>, waiting: ReactNode, failed: (props: P) => ReactNode) {
  let loaded: ComponentType<P> | undefined
  return function LazyPart(props: P) {
    // Undefined while the script is on its way, null when it could not be had.
    const [Part, setPart] = useState<ComponentType<P> | null | undefined>(() => loaded)
    useEffect(() => {
      if (Part !== undefined) return
      let live = true
      load().then(
        (part) => {
          loaded = part
          if (live) setPart(() => part)
        },
        () => {
          if (live) setPart(null)
        },
      )
      return () => {
        live = false
      }
    }, [Part])
    if (Part) return <Part {...props} />
    return Part === null ? failed(props) : waiting
  }
}

/** A page of the app, loaded when it is first opened. */
export function lazyPage<P extends object>(load: () => Promise<ComponentType<P>>) {
  return lazyPart(load, <Note>Loading the page…</Note>, () => <Unloaded what="page" />)
}
