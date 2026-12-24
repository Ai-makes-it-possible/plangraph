import { useEffect, useState, type ComponentType } from "react"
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

/** What stands where a page's script could not be had. A browser may keep a failed load, so the way out is to load the whole page again. */
function Unloaded() {
  return (
    <div role="alert" className="flex flex-col items-start p-4 text-sm text-muted-foreground sm:p-6">
      <p>This page could not be loaded. A newer release may have replaced it.</p>
      <LoadAgain />
    </div>
  )
}

/**
 * A page whose script is loaded when the page is first opened; after that it stands at once.
 * React's own `lazy` is not used: it holds a loaded page back until a timer has run.
 */
export function lazyPage<P extends object>(load: () => Promise<ComponentType<P>>) {
  let loaded: ComponentType<P> | undefined
  return function LazyPage(props: P) {
    // Undefined while the script is on its way, null when it could not be had.
    const [Page, setPage] = useState<ComponentType<P> | null | undefined>(() => loaded)
    useEffect(() => {
      if (Page !== undefined) return
      let live = true
      load().then(
        (page) => {
          loaded = page
          if (live) setPage(() => page)
        },
        () => {
          if (live) setPage(null)
        },
      )
      return () => {
        live = false
      }
    }, [Page])
    if (Page) return <Page {...props} />
    return Page === null ? <Unloaded /> : <Note>Loading the page…</Note>
  }
}
