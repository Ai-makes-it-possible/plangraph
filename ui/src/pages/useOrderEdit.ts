import { useCallback, useEffect, useState } from "react"
import { strings } from "@/data/check"
import { noteOrder, saveOrder, undoOrder, type InEffect, type Order, type OrderRequest } from "@/data/owner"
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
  /** The request went out and whether it was saved is not known. */
  unsure: boolean
}

/** The order a 409 names; null when it names none. */
function orderOf(held: InEffect | undefined): Order | null {
  if (!held?.login || !held.at) return null
  return { order: strings(held.value), login: held.login, at: held.at, seq: held.seq }
}

/** The edit mode of the project order, its save and the undo of the saved one. */
export function useOrderEdit(owner: Owner) {
  const [draft, setDraft] = useState<Draft | null>(null)
  const [status, setStatus] = useState<OrderStatus | null>(null)
  const [busy, setBusy] = useState(false)
  const { hold, read, note, viewer, pendingUndo, setPendingUndo } = owner
  // The viewer whose draft and words these are; they are hidden from any other.
  const [by, setBy] = useState<string | null>(null)
  const mine = by === viewer
  const editing = mine && draft !== null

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
    const sent: Draft = { ...from, request, unsure: true }
    setDraft(sent)
    setStatus({ kind: "saving" })
    setBusy(true)
    const outcome = await saveOrder(request, { unsure: from.unsure, onUnknown: () => setStatus({ kind: "unconfirmed" }) })
    if (outcome.kind === "saved") {
      const { login, at, seq } = outcome
      note(viewer, (state) => noteOrder(state, { order: request.order, login, at, seq }))
      leave()
      void read()
    } else if (outcome.kind === "conflict") {
      const newer = orderOf(outcome.inEffect)
      if (newer && newer.seq !== request.replaces) {
        note(viewer, (state) => noteOrder(state, newer))
        setDraft({ ...sent, unsure: false })
        setStatus({ kind: "conflict", order: newer })
      } else {
        setDraft({ ...from, base: outcome.inEffect?.seq ?? from.base, request: null, unsure: false })
        setStatus({ kind: "refused", reason: outcome.reason })
      }
    } else if (outcome.kind === "refused") {
      setDraft({ ...sent, unsure: false })
      setStatus({ kind: "refused", reason: outcome.reason })
    } else {
      setStatus({ kind: "unconfirmed" })
    }
    setBusy(false)
  }

  const undo = async () => {
    const request = pendingUndo ?? { request_id: crypto.randomUUID(), replaces: owner.state!.order.seq }
    setBy(viewer)
    setPendingUndo(request)
    setStatus({ kind: "saving" })
    setBusy(true)
    const outcome = await undoOrder(request, { unsure: pendingUndo !== null, onUnknown: () => setStatus({ kind: "unconfirmed" }) })
    if (outcome.kind !== "unknown") setPendingUndo(null)
    if (outcome.kind === "saved") {
      // The former order is what the service reads back, not something the page remembers.
      setStatus((await read()) ? null : { kind: "undoneUnread" })
    } else if (outcome.kind === "conflict") {
      const newer = orderOf(outcome.inEffect)
      if (newer) note(viewer, (state) => noteOrder(state, newer))
      setStatus({ kind: "notUndone" })
    } else {
      setStatus(outcome.kind === "refused" ? { kind: "refused", reason: outcome.reason } : { kind: "unconfirmed" })
    }
    setBusy(false)
  }

  return {
    draft: mine ? draft : null,
    status: mine ? status : null,
    busy,
    start: (order: string[]) => {
      setBy(viewer)
      setStatus(null)
      setDraft({ order, base: owner.state!.order.seq, request: null, unsure: false })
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
        return order === old.order ? old : { ...old, order, request: null, unsure: false }
      })
      setStatus(null)
    }, []),
    save: () => save(draft!),
    saveAnyway: () => status?.kind === "conflict" && save({ order: draft!.order, base: status.order.seq, request: null, unsure: false }),
    undo,
  }
}
