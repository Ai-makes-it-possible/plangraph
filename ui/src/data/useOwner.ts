import { useCallback, useEffect, useMemo, useRef, useState } from "react"
import { dropStored, readStored, writeStored } from "@/lib/useStored"
import { num, raw, str } from "./check"
import { loadOwnerState, merge, type OwnerState, type Unread, type UndoRequest } from "./owner"

const EVERY_MS = 60_000
const UNDO = "plangraph-ui.undo"

function readUndo(): UndoRequest | null {
  try {
    const stored = raw(JSON.parse(readStored(UNDO) ?? "null"))
    const [id, replaces] = [str(stored.request_id), num(stored.replaces)]
    return id && replaces !== null ? { request_id: id, replaces } : null
  } catch {
    return null
  }
}

export interface Owner {
  /** The last state that was read; null before the first one. */
  state: OwnerState | null
  /** Why the latest read failed; null when it worked. */
  failure: Unread | null
  /** A first read has come back. */
  known: boolean
  canWrite: boolean
  /** Reads anew; the state then held, or null when the read failed. */
  read: () => Promise<OwnerState | null>
  /** Stops the reads by time while something is being edited, as long as saving is possible. */
  hold: (on: boolean) => void
  /** Takes in what the service has confirmed, ahead of the next read. */
  note: (change: (state: OwnerState) => OwnerState) => void
  /** The undo that was sent and has no known outcome. */
  pendingUndo: UndoRequest | null
  setPendingUndo: (request: UndoRequest | null) => void
}

/** The state of the service, read at the start, every 60 seconds and when the window gets the focus. */
export function useOwner(): Owner {
  const held = useRef<OwnerState | null>(null)
  const [view, setView] = useState<Pick<Owner, "state" | "failure" | "known">>({ state: null, failure: null, known: false })
  const started = useRef(0)
  const applied = useRef(0)
  const paused = useRef(false)
  const writable = useRef(false)
  // Kept in the browser, so that an undo without a known outcome is the same one after a reload.
  const [pendingUndo, setUndo] = useState(readUndo)
  const setPendingUndo = useCallback((request: UndoRequest | null) => {
    if (request) writeStored(UNDO, JSON.stringify(request))
    else dropStored(UNDO)
    setUndo(request)
  }, [])

  const read = useCallback(async () => {
    const mine = ++started.current
    const result = await loadOwnerState()
    // A read that started before the one already shown says nothing new.
    if (mine < applied.current) return result.ok ? held.current : null
    applied.current = mine
    if (result.ok) held.current = merge(held.current, result.data)
    writable.current = result.ok && result.data.canWrite
    setView({ state: held.current, failure: result.ok ? null : result.reason, known: true })
    return result.ok ? held.current : null
  }, [])
  const hold = useCallback((on: boolean) => {
    paused.current = on
  }, [])
  const note = useCallback((change: (state: OwnerState) => OwnerState) => {
    if (!held.current) return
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
  return useMemo(
    () => ({ ...view, canWrite, read, hold, note, pendingUndo, setPendingUndo }),
    [view, canWrite, read, hold, note, pendingUndo, setPendingUndo],
  )
}
