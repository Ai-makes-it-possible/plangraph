import { useCallback, useEffect, useState } from "react"
import { strings } from "@/data/check"
import { noteOrder, type Order } from "@/data/owner"
import type { InEffect, OrderRequest } from "@/data/send"
import type { Owner } from "@/data/useOwner"

export type OrderStatus =
  | { kind: "saving" }
  | { kind: "unconfirmed" }
  | { kind: "refused"; reason: string }
  /** A newer order than the one replaced is in force; which one, the state of the owner says. */
  | { kind: "conflict" }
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

/** What one viewer is doing with the order. */
interface Work {
  n: number
  draft: Draft | null
  status: OrderStatus | null
  busy: boolean
}
const idle = (n: number): Work => ({ n, draft: null, status: null, busy: false })

/** The edit mode of the project order, its save and the undo of the saved one. */
export function useOrderEdit(owner: Owner) {
  const { hold, read, pendingUndo } = owner
  const { n } = owner.viewer
  const [work, setWork] = useState(() => idle(n))
  // The edit of a viewer who ended is closed, and what its requests still bring goes nowhere.
  const { draft, status, busy } = work.n === n ? work : idle(n)
  const editing = draft !== null

  useEffect(() => {
    hold(editing)
    return () => hold(false)
  }, [editing, hold])

  // A draft aims at the order that the last reading cannot read, and such a reading ends an older conflict. A
  // request whose outcome is open, or that is under way, stays as it was sent.
  const order = owner.state?.order
  useEffect(() => {
    if (!order?.unreadable || !draft || draft.unsure || busy) return
    if (status?.kind !== "conflict" && (draft.request?.replaces ?? draft.base) === order.seq) return
    update(n, { draft: { ...draft, base: order.seq, request: null, unsure: false }, status: null })
  }, [order, draft, status, busy])

  /** Changes the work of viewer `of`, and of no later one. */
  const update = (of: number, change: Partial<Work>) => setWork((old) => (old.n === of ? { ...old, ...change } : old))

  const save = async (from: Draft) => {
    const service = owner.service()
    const request = from.request ?? { request_id: crypto.randomUUID(), order: from.order, replaces: from.base }
    const sent: Draft = { ...from, request, unsure: true }
    update(n, { draft: sent, status: { kind: "saving" }, busy: true })
    const outcome = await service.order(request, { unsure: from.unsure, onUnknown: () => update(n, { status: { kind: "unconfirmed" } }) })
    if (outcome.kind === "saved") {
      const { login, at, seq } = outcome
      service.note((state) => noteOrder(state, { order: request.order, login, at, seq }))
      update(n, idle(n))
      void read()
    } else if (outcome.kind === "conflict") {
      const newer = orderOf(outcome.inEffect)
      if (newer && newer.seq !== request.replaces) {
        service.note((state) => noteOrder(state, newer))
        update(n, { draft: { ...sent, unsure: false }, status: { kind: "conflict" }, busy: false })
      } else {
        const draft = { ...from, base: outcome.inEffect?.seq ?? from.base, request: null, unsure: false }
        const reason = outcome.inEffect?.unreadable ? "a saved order is there that this page cannot read; save again to replace it" : outcome.reason
        update(n, { draft, status: { kind: "refused", reason }, busy: false })
      }
    } else if (outcome.kind === "refused") {
      update(n, { draft: { ...sent, unsure: false }, status: { kind: "refused", reason: outcome.reason }, busy: false })
    } else {
      update(n, { status: { kind: "unconfirmed" }, busy: false })
    }
  }

  const undo = async () => {
    const service = owner.service()
    const request = pendingUndo ?? { request_id: crypto.randomUUID(), replaces: owner.state!.order.seq }
    service.keepUndo(request)
    setWork({ n, draft: null, status: { kind: "saving" }, busy: true })
    const outcome = await service.undo(request, { unsure: pendingUndo !== null, onUnknown: () => update(n, { status: { kind: "unconfirmed" } }) })
    if (outcome.kind !== "unknown") service.dropUndo(request)
    if (outcome.kind === "saved") {
      // The former order is what the service reads back, not something the page remembers.
      update(n, { status: (await read()) ? null : { kind: "undoneUnread" }, busy: false })
    } else if (outcome.kind === "conflict") {
      const newer = orderOf(outcome.inEffect)
      if (newer) service.note((state) => noteOrder(state, newer))
      update(n, { status: { kind: "notUndone" }, busy: false })
    } else {
      update(n, { status: outcome.kind === "refused" ? { kind: "refused", reason: outcome.reason } : { kind: "unconfirmed" }, busy: false })
    }
  }

  return {
    draft,
    status,
    busy,
    start: (order: string[]) => setWork({ ...idle(n), draft: { order, base: owner.state!.order.seq, request: null, unsure: false } }),
    cancel: () => {
      setWork(idle(n))
      void read()
    },
    keepNewer: () => setWork(idle(n)),
    change: useCallback((move: (order: string[]) => string[]) => {
      setWork((old) => {
        if (!old.draft) return old
        const order = move(old.draft.order)
        const draft = order === old.draft.order ? old.draft : { ...old.draft, order, request: null, unsure: false }
        return { ...old, draft, status: null }
      })
    }, []),
    save: () => save(draft!),
    saveAnyway: () => status?.kind === "conflict" && save({ order: draft!.order, base: owner.state!.order.seq, request: null, unsure: false }),
    undo,
  }
}
