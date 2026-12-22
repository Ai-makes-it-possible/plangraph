import { useCallback, useEffect, useMemo, useRef, useState } from "react"
import { dropStored, readStored, writeStored } from "@/lib/useStored"
import { num, raw, str } from "./check"
import { loadOwnerState, merge, viewerOf, type OwnerState, type Unread, type UndoRequest } from "./owner"

const EVERY_MS = 60_000
const UNDO = "plangraph-ui.undo"

interface Undo {
  request: UndoRequest
  /** The viewer who sent it. */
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

export interface Owner {
  /** The last state that was read; null before the first one and once the login is not admitted. */
  state: OwnerState | null
  /** Who that state was read for; what is typed or saved on the page belongs to it. */
  viewer: string | null
  /** Why the latest read failed; null when it worked. */
  failure: Unread | null
  /** A first read has come back. */
  known: boolean
  /** When the latest read that worked was started; null before one and for a viewer who may not write. */
  readAt: number | null
  canWrite: boolean
  /** Reads anew; the state then held, or null when the read failed. */
  read: () => Promise<OwnerState | null>
  /** Stops the reads by time while something is being edited, as long as saving is possible. */
  hold: (on: boolean) => void
  /** Takes in what the service has confirmed to `viewer`, ahead of the next read. */
  note: (viewer: string | null, change: (state: OwnerState) => OwnerState) => void
  /** The undo of this viewer that was sent and has no known outcome. */
  pendingUndo: UndoRequest | null
  setPendingUndo: (request: UndoRequest | null) => void
}

/** The state of the service, read at the start, every 60 seconds and when the window gets the focus. */
export function useOwner(): Owner {
  const held = useRef<OwnerState | null>(null)
  const [view, setView] = useState<Pick<Owner, "state" | "failure" | "known" | "readAt">>({ state: null, failure: null, known: false, readAt: null })
  const started = useRef(0)
  const applied = useRef(0)
  const paused = useRef(false)
  const writable = useRef(false)
  // Kept in the tab, so that an undo without a known outcome is the same one after a reload.
  const [undo, setUndo] = useState(readUndo)
  const setPendingUndo = useCallback((request: UndoRequest | null) => {
    const by = held.current && viewerOf(held.current)
    if (request && by) writeStored(UNDO, JSON.stringify({ ...request, by }))
    else dropStored(UNDO)
    setUndo(request && by ? { request, by } : null)
  }, [])

  const read = useCallback(async () => {
    const mine = ++started.current
    const at = Date.now()
    const result = await loadOwnerState()
    // A read that started before the one already shown says nothing new.
    if (mine < applied.current) return result.ok ? held.current : null
    applied.current = mine
    if (result.ok) held.current = merge(held.current, result.data)
    // A login that is not admitted keeps nothing of what was read for it.
    else if (result.reason === "refused") held.current = null
    writable.current = result.ok && result.data.canWrite
    const readAt = (old: number | null) => (result.ok ? (result.data.canWrite ? at : null) : result.reason === "refused" ? null : old)
    setView((old) => ({ state: held.current, failure: result.ok ? null : result.reason, known: true, readAt: readAt(old.readAt) }))
    return result.ok ? held.current : null
  }, [])
  const hold = useCallback((on: boolean) => {
    paused.current = on
  }, [])
  const note = useCallback((viewer: string | null, change: (state: OwnerState) => OwnerState) => {
    if (!held.current || viewerOf(held.current) !== viewer) return
    held.current = change(held.current)
    setView((old) => ({ ...old, state: held.current }))
  }, [])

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
  const viewer = view.state && viewerOf(view.state)
  const pendingUndo = undo && undo.by === viewer ? undo.request : null
  return useMemo(
    () => ({ ...view, viewer, canWrite, read, hold, note, pendingUndo, setPendingUndo }),
    [view, viewer, canWrite, read, hold, note, pendingUndo, setPendingUndo],
  )
}
