import { useCallback, useEffect, useMemo, useRef, useState } from "react"
import { dropStored, readStored, writeStored } from "@/lib/useStored"
import { num, raw, str } from "./check"
import { loadOwnerState, type OwnerState, type Unread } from "./owner"
import type { UndoRequest } from "./send"
import { forgetQuestions, learnedBy } from "./useNewerQuestions"
import { keptUnder, Session, type Viewer } from "./viewer"

const EVERY_MS = 60_000
const UNDO = "plangraph-ui.undo"

interface Undo {
  request: UndoRequest
  /** The login who sent it. */
  by: string
}

function readUndo(): Undo | null {
  try {
    const stored = raw(JSON.parse(readStored(UNDO) ?? "null"))
    const [id, replaces, by] = [str(stored.request_id), num(stored.replaces), str(stored.by)]
    return id && replaces !== null && by ? { request: { request_id: id, replaces }, by } : null
  } catch {
    return null
  }
}

/** What one viewer sends and takes in with, from the action that starts it to its last reply. */
export type Service = ReturnType<Session["service"]> & {
  /** Keeps an undo for this viewer until its outcome is known. */
  keepUndo: (request: UndoRequest) => void
  dropUndo: (request: UndoRequest) => void
}

export interface Owner {
  viewer: Viewer
  /**
   * Rises on refusal, on recovery and when the viewer's login or access changes.
   * Data and learned questions of the former viewer are dropped with it.
   */
  person: number
  /** The last state that was read for the viewer; null while none is known. */
  state: OwnerState | null
  /** Why the latest read failed; null when it worked. */
  failure: Unread | null
  /** A first read has come back. */
  known: boolean
  /** When the latest read that worked was started; null before one and for a viewer who may not write. */
  readAt: number | null
  /** Saving is possible now. */
  canWrite: boolean
  /** Typing is possible: the viewer is known and may write. */
  mayType: boolean
  /**
   * Reads anew; the state then held, or null when the read failed. `afterReply`: the service has just
   * answered a write, so only a refusal of the login counts against saving.
   */
  read: (afterReply?: boolean) => Promise<OwnerState | null>
  /** Stops the reads by time while something is being edited, as long as saving is possible. */
  hold: (on: boolean) => void
  service: () => Service
  /** The undo of this viewer that was sent and has no known outcome. */
  pendingUndo: UndoRequest | null
}

type View = Pick<Owner, "viewer" | "person" | "state" | "failure" | "known" | "readAt">

/** The state of the service, read at the start, every 60 seconds and when the window gets the focus. */
export function useOwner(): Owner {
  const [session] = useState(() => new Session())
  const [view, setView] = useState<View>({ viewer: session.viewer, person: 0, state: null, failure: null, known: false, readAt: null })
  const started = useRef(0)
  const applied = useRef(0)
  /** How many readings have been answered with a state. */
  const answered = useRef(0)
  const paused = useRef(false)
  const person = useRef(0)
  const denied = useRef(false)
  const writable = useRef(false)
  // Kept in the tab, so that an undo without a known outcome is the same one after a reload.
  const [undo, setUndo] = useState(readUndo)
  const show = useCallback(
    (over: Partial<View> = {}) =>
      setView((old) => {
        const next = { ...old, ...over, viewer: session.viewer, person: person.current, state: session.state }
        return { ...next, readAt: session.state?.canWrite ? next.readAt : null }
      }),
    [session],
  )

  /** Drops the old data once when the proxy refuses the login. */
  const revoke = useCallback(() => {
    if (denied.current) return
    denied.current = true
    forgetQuestions()
    person.current++
  }, [])

  /** Applies the newest admitted state and clears data that belonged to a former viewer. */
  const read = useCallback(async (afterReply = false) => {
    const mine = ++started.current
    const before = answered.current
    const at = Date.now()
    const result = await loadOwnerState()
    const refused = !result.ok && result.reason === "refused"
    // A refused login counts whenever its reply comes, and no reading then under way is taken after it.
    if (refused) applied.current = ++started.current
    // A read that started before the one already shown says nothing new.
    else if (mine < applied.current) return result.ok ? session.state : null
    else if (result.ok) {
      applied.current = mine
      answered.current++
    } else if (afterReply || answered.current !== before) {
      // Any other failure says nothing against a reply that came while this one was under way.
      return null
    }
    if (result.ok) {
      const former = session.state ? session.viewer.n : null
      session.read(result.data)
      const { login, n } = session.viewer
      // The stored questions say for whom they were learned also after a reload.
      const learned = learnedBy()
      if (denied.current || (former !== null && former !== n) || (login && learned && learned !== login)) {
        forgetQuestions()
        person.current++
      }
      denied.current = false
    } else if (refused) {
      session.end(session.viewer.n)
      revoke()
    }
    writable.current = result.ok && result.data.canWrite
    show({ failure: result.ok ? null : result.reason, known: true, ...(result.ok && { readAt: at }) })
    return result.ok ? session.state : null
  }, [session, revoke, show])
  const hold = useCallback((on: boolean) => {
    paused.current = on
  }, [])
  const service = useCallback((): Service => {
    const by = keptUnder(session.viewer)
    const sends = session.service((refresh) => {
      // A read under way may still answer for the viewer who just ended.
      applied.current = ++started.current
      writable.current = false
      revoke()
      show({ failure: "refused", known: true })
      // A write can be refused for the wrong name. A refused history read waits for the usual refresh.
      if (refresh) void read()
    })
    return {
      ...sends,
      note: (change) => {
        sends.note(change)
        show()
      },
      keepUndo: (request) => {
        if (!by) return
        writeStored(UNDO, JSON.stringify({ ...request, by }))
        setUndo({ request, by })
      },
      dropUndo: (request) => {
        if (readUndo()?.request.request_id !== request.request_id) return
        dropStored(UNDO)
        setUndo(null)
      },
    }
  }, [session, revoke, show, read])

  useEffect(() => {
    void read()
    const refresh = () => void read()
    // While an edit is open time brings no read, unless saving was not possible and may be again.
    const timer = setInterval(() => {
      if (!paused.current || !writable.current) refresh()
    }, EVERY_MS)
    addEventListener("focus", refresh)
    return () => {
      clearInterval(timer)
      removeEventListener("focus", refresh)
    }
  }, [read])

  const canWrite = view.failure === null && view.state?.canWrite === true
  const mayType = keptUnder(view.viewer) !== null
  const pendingUndo = undo && undo.by === keptUnder(view.viewer) ? undo.request : null
  return useMemo(
    () => ({ ...view, canWrite, mayType, read, hold, service, pendingUndo }),
    [view, canWrite, mayType, read, hold, service, pendingUndo],
  )
}
