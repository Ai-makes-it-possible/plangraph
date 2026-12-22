import { useCallback, useEffect, useRef, useState } from "react"
import { saveOrder, undoOrder, type Order, type OrderRequest, type UndoRequest } from "@/data/owner"
import type { Owner } from "@/data/useOwner"

export type OrderStatus =
  | { kind: "saving" }
  | { kind: "unconfirmed" }
  | { kind: "refused"; reason: string }
  | { kind: "conflict"; order: Order }
  | { kind: "notUndone" }
  | { kind: "undoneUnread" }

export interface Draft {
  /** The whole list that "Save" sends. */
  order: string[]
  /** The number of the order it was made from. */
  base: number
  /** Kept while the draft stays as it was sent, so that it is repeated and not sent twice. */
  request: OrderRequest | null
}

/** The edit mode of the project order, its save and the undo of the saved one. */
export function useOrderEdit(owner: Owner) {
  const [draft, setDraft] = useState<Draft | null>(null)
  const [status, setStatus] = useState<OrderStatus | null>(null)
  const [busy, setBusy] = useState(false)
  const undoing = useRef<UndoRequest | null>(null)
  const { hold, read, note } = owner
  const editing = draft !== null

  useEffect(() => {
    hold(editing)
    return () => hold(false)
  }, [editing, hold])

  const leave = () => {
    setDraft(null)
    setStatus(null)
  }

  const save = async (from: Draft) => {
    const request = from.request ?? { request_id: crypto.randomUUID(), order: from.order, replaces: from.base }
    setDraft({ ...from, request })
    setStatus({ kind: "saving" })
    setBusy(true)
    const outcome = await saveOrder(request, { onUnknown: () => setStatus({ kind: "unconfirmed" }) })
    if (outcome.kind === "saved") {
      const { login, at, seq } = outcome
      note((state) => ({ ...state, order: { order: request.order, login, at, seq } }))
      leave()
      void read()
    } else if (outcome.kind === "conflict") {
      const now = await read()
      if (now && now.order.seq !== request.replaces) {
        setStatus({ kind: "conflict", order: now.order })
      } else {
        setDraft({ ...from, request: null })
        setStatus({ kind: "refused", reason: outcome.reason })
      }
    } else {
      setStatus(outcome.kind === "refused" ? { kind: "refused", reason: outcome.reason } : { kind: "unconfirmed" })
    }
    setBusy(false)
  }

  const undo = async () => {
    const replaces = owner.state!.order.seq
    if (undoing.current?.replaces !== replaces) undoing.current = { request_id: crypto.randomUUID(), replaces }
    setStatus({ kind: "saving" })
    setBusy(true)
    const outcome = await undoOrder(undoing.current, { onUnknown: () => setStatus({ kind: "unconfirmed" }) })
    if (outcome.kind === "saved") {
      // The former order is what the service reads back, not something the page remembers.
      setStatus((await read()) ? null : { kind: "undoneUnread" })
    } else if (outcome.kind === "conflict") {
      await read()
      setStatus({ kind: "notUndone" })
    } else {
      setStatus(outcome.kind === "refused" ? { kind: "refused", reason: outcome.reason } : { kind: "unconfirmed" })
    }
    setBusy(false)
  }

  return {
    draft,
    status,
    busy,
    start: (order: string[]) => {
      setStatus(null)
      setDraft({ order, base: owner.state!.order.seq, request: null })
    },
    cancel: () => {
      leave()
      void read()
    },
    keepNewer: leave,
    change: useCallback((move: (order: string[]) => string[]) => {
      setDraft((old) => {
        if (!old) return old
        const order = move(old.order)
        return order === old.order ? old : { ...old, order, request: null }
      })
      setStatus(null)
    }, []),
    save: () => save(draft!),
    saveAnyway: () => status?.kind === "conflict" && save({ order: draft!.order, base: status.order.seq, request: null }),
    undo,
  }
}
