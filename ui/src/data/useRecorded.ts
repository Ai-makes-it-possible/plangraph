import { useEffect, useState } from "react"
import type { PastRead } from "./owner"
import type { Owner } from "./useOwner"

const NONE: PastRead = { items: new Map(), loading: false, readAt: null, failed: false }
/** Until the service has read the whole past, it is asked again this often. */
const AGAIN_MS = 2000
/** After a reading that failed: as long as the service waits before it reads again. */
const PAUSE_MS = 30_000

/** What the service holds of the past, read by the page that shows it, and only for the owner. */
export function useRecorded(owner: Owner, needed = true): PastRead {
  const { service, viewer } = owner
  const admitted = needed && !!owner.state?.canWrite && !owner.state.testKey
  const [past, setPast] = useState(NONE)
  useEffect(() => {
    if (!admitted) return
    const viewing = service()
    let live = true
    let timer: ReturnType<typeof setTimeout> | undefined
    // Whether the service has answered, and how often in a row it was not there since.
    let [heard, missing] = [false, 0]
    const read = () =>
      void viewing.history().then((found) => {
        if (!live || !viewing.current() || found === "refused") return
        if (found === null) {
          missing++
          // One missing answer may be a restart. Two, and none before, say that the path is not passed on.
          if (missing > 1) setPast((held) => ({ ...held, loading: false, failed: true, off: !heard }))
          if (heard || missing === 1) timer = setTimeout(read, PAUSE_MS)
          return
        }
        ;[heard, missing] = [true, 0]
        if (found === "unread") {
          // What was held stays.
          setPast((held) => ({ ...held, loading: false, failed: true }))
          timer = setTimeout(read, PAUSE_MS)
          return
        }
        setPast(found)
        if (found.loading) timer = setTimeout(read, AGAIN_MS)
        else if (found.failed) timer = setTimeout(read, PAUSE_MS)
      })
    read()
    return () => {
      live = false
      clearTimeout(timer)
    }
  }, [admitted, service, viewer.n])
  return admitted ? past : NONE
}
